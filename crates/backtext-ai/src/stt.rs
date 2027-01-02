use anyhow::{bail, Result};
use backtext_core::{AiProviderSettings, BacktextEvent, EventBus, WhisperModelInfo};
use backtext_storage::secrets::{SecretVault, KEY_DEEPGRAM, KEY_GROQ, KEY_OPENAI, KEY_OPENROUTER};
use base64::{engine::general_purpose::STANDARD as BASE64_STANDARD, Engine as _};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use tokio::sync::Mutex as AsyncMutex;

pub const OPENROUTER_STT_URL: &str = "https://openrouter.ai/api/v1/audio/transcriptions";
pub const DEFAULT_OPENROUTER_NEMOTRON_MODEL: &str = "nvidia/nemotron-3.5-transcribe";

struct CrispasrServerProc {
    backend: String,
    model_path: PathBuf,
    language: String,
    port: u16,
    ready: bool,
    last_used_at: std::time::Instant,
    child: Child,
}

static CRISPASR_SERVER_STATE: OnceLock<AsyncMutex<Option<CrispasrServerProc>>> = OnceLock::new();

fn crispasr_server_lock() -> &'static AsyncMutex<Option<CrispasrServerProc>> {
    CRISPASR_SERVER_STATE.get_or_init(|| AsyncMutex::new(None))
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
        .map(|c| {
            if c.is_alphanumeric() || c.is_whitespace() {
                c
            } else {
                ' '
            }
        })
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
    words.len() >= 4 && words.iter().all(|w| *w == words[0])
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
    let trimmed = s.trim_start_matches([',', ';', ':', '.', ' ']);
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
        .trim_start_matches(['(', '"', '\'', '„', '«'])
        .to_lowercase();
    if last_token.is_empty() {
        return false;
    }
    const ABBREVS: &[&str] = &[
        "z.b.", "d.h.", "u.a.", "bzw.", "ca.", "dr.", "prof.", "mr.", "mrs.", "ms.", "nr.", "mio.",
        "mrd.", "etc.", "vs.", "bspw.", "inkl.", "exkl.", "ggf.", "evtl.", "usw.", "v.a.",
        "u.a.m.", "st.", "jan.", "feb.", "apr.", "aug.", "sep.", "okt.", "nov.", "dez.",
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
pub fn split_utterances_into_sentences(
    utts: Vec<TranscribedUtterance>,
) -> Vec<TranscribedUtterance> {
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

/// Splits a `verbose_json` segment using its `words` array (when present) at sentence
/// punctuation (`.`, `?`, `!`) or inter-word silence pauses `>= 480ms`.
///
/// Properly distinguishes:
/// - **BPE / SentencePiece token arrays** (such as `whisper-server`, where word-initial tokens carry
///   a leading space or `▁` and continuation subwords like `"ikt"`, `"ier"`, `"fun"`, `"ktion"`,
///   `"iß"`, `"ig"`, `"ails"`, `"'s"`, `"5"` carry NO leading space and MUST be concatenated directly),
/// - **Whole-word arrays** (such as CrispASR `nemotron` or OpenAI/OpenRouter `verbose_json`, where
///   every item is an already-grouped whole word with leading spaces stripped).
///
/// Includes a safety guard against `seg["text"]` so unexpected stripped subword arrays never insert
/// spurious spaces into words (falling back cleanly to `seg["text"]` + sentence splitting).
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

    fn raw_tok_of(w: &serde_json::Value) -> &str {
        w["word"]
            .as_str()
            .or_else(|| w["text"].as_str())
            .unwrap_or("")
    }

    // BPE/SentencePiece token streams mark new words via leading whitespace or '▁' (U+2581).
    let uses_bpe_boundary_markers = words.iter().any(|w| {
        let t = raw_tok_of(w);
        t.starts_with(char::is_whitespace) || t.starts_with('\u{2581}')
    });

    // Pre-parse non-empty tokens while preserving standalone whitespace/'▁' word-start markers.
    struct ParsedTok {
        text: String,
        starts_word: bool,
        start_ms: u64,
        end_ms: u64,
    }
    let mut parsed: Vec<ParsedTok> = Vec::with_capacity(words.len());
    let mut pending_word_start = false;

    for w in words {
        let raw = raw_tok_of(w);
        if raw.is_empty() {
            continue;
        }
        let normalized = raw.replace('\u{2581}', " ");
        let leading_ws = normalized.starts_with(char::is_whitespace);
        let trimmed = normalized.trim();
        if trimmed.is_empty() {
            // Standalone space / '▁' token marks the start of the very next token
            pending_word_start = true;
            continue;
        }
        let w_start = (w["start"]
            .as_f64()
            .or_else(|| w["t_dtw"].as_f64())
            .unwrap_or(0.0)
            .max(0.0)
            * 1000.0) as u64;
        let w_end = (w["end"]
            .as_f64()
            .unwrap_or(w_start as f64 / 1000.0 + 0.25)
            .max(0.0)
            * 1000.0) as u64;

        let starts_word = if uses_bpe_boundary_markers {
            leading_ws || pending_word_start || parsed.is_empty()
        } else {
            true
        };
        pending_word_start = false;

        parsed.push(ParsedTok {
            text: trimmed.to_string(),
            starts_word,
            start_ms: w_start,
            end_ms: w_end,
        });
    }

    if parsed.len() < 2 {
        return false;
    }

    let mut tmp_out: Vec<TranscribedUtterance> = Vec::new();
    let mut cur_text = String::new();
    let mut cur_start: Option<u64> = None;
    let mut cur_end: u64 = 0;

    let flush = |dst: &mut Vec<TranscribedUtterance>,
                 cur_text: &mut String,
                 cur_start: &mut Option<u64>,
                 cur_end: u64| {
        if let Some(st) = cur_start.take() {
            if !cur_text.trim().is_empty() {
                push_or_stitch_whisper_segment(dst, cur_text, st, cur_end.max(st + 350), 0.94);
            }
        }
        cur_text.clear();
    };

    for idx in 0..parsed.len() {
        let tok = &parsed[idx];

        // Flush on clear inter-word pause >= 480ms ONLY at a true word boundary (never mid-word!)
        if cur_start.is_some()
            && tok.starts_word
            && tok.start_ms.saturating_sub(cur_end) >= 480
            && cur_text.split_whitespace().count() >= 2
        {
            flush(&mut tmp_out, &mut cur_text, &mut cur_start, cur_end);
        }

        if cur_start.is_none() {
            cur_start = Some(tok.start_ms);
        }

        if !cur_text.is_empty() {
            let first = tok.text.chars().next();
            let attaches_directly = matches!(
                first,
                Some(',' | '.' | '!' | '?' | ';' | ':' | '…' | ')' | ']' | '»' | '”' | '\'' | '’')
            );
            let is_decimal_continuation = first.map(|c| c.is_ascii_digit()).unwrap_or(false)
                && cur_text.ends_with('.')
                && cur_text
                    .chars()
                    .rev()
                    .nth(1)
                    .map(|c| c.is_ascii_digit())
                    .unwrap_or(false);

            if tok.starts_word && !attaches_directly && !is_decimal_continuation {
                cur_text.push(' ');
            }
        }
        cur_text.push_str(&tok.text);
        cur_end = cur_end.max(tok.end_ms);

        // Only flush on sentence-ending punctuation if the NEXT token (if any) starts a new word
        // so decimals (`3.` + `5`), domains (`example.` + `com`), or multi-punct (`?!`) stay intact.
        let next_starts_word = parsed.get(idx + 1).map(|n| n.starts_word).unwrap_or(true);
        let trimmed = cur_text.trim();
        let ends_sentence = trimmed.ends_with(['.', '!', '?', '…']);
        if ends_sentence
            && next_starts_word
            && !(trimmed.ends_with('.') && is_sentence_abbreviation(trimmed))
            && trimmed.split_whitespace().count() >= 2
        {
            flush(&mut tmp_out, &mut cur_text, &mut cur_start, cur_end);
        }
    }
    flush(&mut tmp_out, &mut cur_text, &mut cur_start, cur_end);

    if tmp_out.is_empty() {
        return false;
    }

    // Safety guard: verify reconstructed word count does not inflate spaces compared to `seg["text"]`
    // (protects against any backend returning stripped subword tokens without leading spaces).
    if let Some(seg_text) = seg["text"].as_str() {
        let seg_words = seg_text.split_whitespace().count();
        let out_words: usize = tmp_out
            .iter()
            .map(|u| u.text.split_whitespace().count())
            .sum();
        if seg_words >= 2 && out_words > seg_words + 2 {
            return false;
        }
    }

    out.extend(tmp_out);
    true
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

/// Legacy no-op kept for API compatibility (local Whisper.cpp server was removed in favor of CrispASR Metal).
pub async fn stop_whisper_server() {}

/// Directory storing local NVIDIA Nemotron 3.5 ASR GGUF models (`~/.backtext-data/models/nemotron`).
pub fn nemotron_models_directory() -> PathBuf {
    models_directory().join("nemotron")
}

/// Detects the bundled or system-installed `crispasr` Apple Silicon Metal binary used to run
/// local `NVIDIA Nemotron 3.5 ASR Streaming 0.6B` (GGUF) offline.
pub fn detect_crispasr_binary_path() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("BACKTEXT_CRISPASR_BIN") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("crispasr");
            if bundled.exists() {
                return Some(bundled);
            }
        }
    }
    let home = std::env::var("HOME").unwrap_or_default();
    let local_bin = if home.is_empty() {
        String::new()
    } else {
        format!("{home}/.local/bin/crispasr")
    };
    let candidates = [
        "/Applications/backtext.app/Contents/MacOS/crispasr",
        "/opt/homebrew/bin/crispasr",
        "/usr/local/bin/crispasr",
        "/usr/bin/crispasr",
        local_bin.as_str(),
    ];
    for c in candidates {
        if c.is_empty() {
            continue;
        }
        let p = PathBuf::from(c);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join("crispasr");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

#[derive(Debug, Clone, Copy)]
pub struct CrispasrModelSpec {
    pub id: &'static str,
    pub name: &'static str,
    pub short_label: &'static str,
    pub backend: &'static str,
    pub size_mb: u32,
    pub language_support: &'static str,
    pub download_url: &'static str,
    pub sha256: Option<&'static str>,
    pub supports_hotwords: bool,
    pub disable_lid: bool,
}

/// Verified, audited Apple-Metal GGUF models powered by the bundled `crispasr` (`v0.8.57`) engine.
/// All GGUF conversions come from the official `cstr` CrispASR HuggingFace organization and are
/// SHA-256 verified on download. Additional models can be loaded dynamically via the remote
/// catalog or the custom GGUF importer.
pub(crate) const CRISPASR_MODEL_SPECS: &[CrispasrModelSpec] = &[
    CrispasrModelSpec {
        id: "cohere-transcribe-2-q8_0",
        name: "Cohere Transcribe 2 (2B Q8_0 · Höchste Genauigkeit)",
        short_label: "Cohere Transcribe 2 (2B)",
        backend: "cohere_v2",
        size_mb: 2355,
        language_support: "14 Sprachen + Auto-LID (DE/EN) · 2,07 % DE-WER · 10ms Timestamps · ≥ 16 GB RAM · Metal",
        download_url: "https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/resolve/main/cohere-transcribe-2-q8_0.gguf",
        sha256: Some("4f9e7fa9b5af1f4f993d6984f2218ffa38502a8578dc821f99aecefbea561820"),
        supports_hotwords: false,
        disable_lid: true,
    },
    CrispasrModelSpec {
        id: "cohere-transcribe-2-nano-q8_0",
        name: "Cohere Transcribe 2 Nano (0.45B Q8_0 · Schnell & Kompakt)",
        short_label: "Cohere 2 Nano",
        backend: "cohere_v2",
        size_mb: 504,
        language_support: "14 Sprachen + Auto-LID (DE/EN) · ~56× Echtzeit · 10ms Timestamps · Metal",
        download_url: "https://huggingface.co/cstr/cohere-transcribe-2.0-nano-GGUF/resolve/main/cohere-transcribe-2-nano-q8_0.gguf",
        sha256: Some("190d17c4cc5eb57cea55d4b8dae41ec1c033c6f7e8a7bd1efcd526d0cc4e9037"),
        supports_hotwords: false,
        disable_lid: true,
    },
];

pub(crate) fn find_crispasr_model_spec(
    model_id: &str,
) -> crate::stt_catalog::DynamicCrispasrModelSpec {
    let trimmed = model_id.trim();
    let specs = crate::stt_catalog::merged_crispasr_specs();
    specs
        .iter()
        .find(|s| s.id == trimmed)
        .or_else(|| specs.iter().find(|s| s.id == "cohere-transcribe-2-q8_0"))
        .cloned()
        .unwrap_or_else(|| {
            crate::stt_catalog::DynamicCrispasrModelSpec::from(&CRISPASR_MODEL_SPECS[0])
        })
}

/// Maps backtext's ISO-639-1 STT language code (`"de"`, `"en"`, `"auto"`) to Nemotron 3.5's
/// canonical locale tag (`"de-DE"`, `"en-US"`, `"auto"`).
pub fn map_nemotron_language(iso_lang: &str) -> &'static str {
    match iso_lang.trim().to_lowercase().as_str() {
        "de" | "de-de" => "de-DE",
        "en" | "en-us" | "en-gb" => "en-US",
        _ => "auto",
    }
}

/// Resolves the language argument passed to `crispasr --backend <backend>` so every local engine
/// runs 100% offline without attempting to download external LID helper models:
/// - `nemotron`: canonical locale tags (`"de-DE"`, `"en-US"`, `"auto"`).
/// - `parakeet` (`Fluid Speech Pro`, `Parakeet Ultra`): native 25-EU auto-detection; explicit ISO
///   code or `"auto"` paired with `--lid-backend off`.
/// - `cohere` (v1 03-2026): requires one of its 14 supported ISO-639-1 codes (`ar, de, el, en, es, fr, it, ja,
///   ko, nl, pl, pt, vi, zh`). Maps `"auto"` cleanly to the user's profile language (`de`/`en`)
///   so Cohere never triggers external LID downloads or silently decodes a wrong language.
/// - `cohere_v2` (Cohere Transcribe 2 / Nano): supports native automatic language detection (`"auto"`)
///   across its 14 languages without an external LID model, and rejects unsupported explicit codes.
///   Passes explicit codes in its 14-language whitelist directly and falls back to `"auto"` otherwise.
pub fn resolve_crispasr_backend_language(
    backend: &str,
    iso_lang: &str,
    profile_lang_code: &str,
) -> String {
    const COHERE_LANGS: &[&str] = &[
        "ar", "de", "el", "en", "es", "fr", "it", "ja", "ko", "nl", "pl", "pt", "vi", "zh",
    ];
    let norm = |s: &str| -> String {
        s.trim()
            .split(['-', '_'])
            .next()
            .unwrap_or("")
            .to_lowercase()
    };
    match backend {
        "nemotron" => map_nemotron_language(iso_lang).to_string(),
        "cohere" => {
            let primary = norm(iso_lang);
            if primary != "auto" && COHERE_LANGS.contains(&primary.as_str()) {
                return primary;
            }
            let prof = norm(profile_lang_code);
            if COHERE_LANGS.contains(&prof.as_str()) {
                return prof;
            }
            "en".to_string()
        }
        "cohere_v2" => {
            let primary = norm(iso_lang);
            if !primary.is_empty() && primary != "auto" && COHERE_LANGS.contains(&primary.as_str())
            {
                primary
            } else {
                "auto".to_string()
            }
        }
        // `parakeet` (`fluid-speech-pro`, `parakeet-ultra`) natively handles all 25 EU languages
        // including DE/EN code-switching when `--lid-backend off` is passed.
        _ => {
            let primary = norm(iso_lang);
            if primary.is_empty() {
                "auto".to_string()
            } else {
                primary
            }
        }
    }
}

/// Returns `true` if a 16-bit PCM WAV buffer is pure/near-total digital silence (peak < 0.0015).
/// Used as an extra offline safety gate for Cohere Transcribe 2B, which can hallucinate filler
/// sentences on pure silence when called without VAD.
pub fn wav_pcm16_is_near_silent(wav_bytes: &[u8]) -> bool {
    if wav_bytes.len() <= 44 || &wav_bytes[0..4] != b"RIFF" || &wav_bytes[8..12] != b"WAVE" {
        return false;
    }
    // Locate the `data` chunk cleanly (usually at byte 36, but tolerates extra header chunks)
    let mut pos = 12usize;
    while pos + 8 <= wav_bytes.len() {
        let chunk_id = &wav_bytes[pos..pos + 4];
        let chunk_len = u32::from_le_bytes([
            wav_bytes[pos + 4],
            wav_bytes[pos + 5],
            wav_bytes[pos + 6],
            wav_bytes[pos + 7],
        ]) as usize;
        pos += 8;
        if chunk_id == b"data" {
            let end = (pos + chunk_len).min(wav_bytes.len());
            let data = &wav_bytes[pos..end];
            if data.len() < 32 {
                return true;
            }
            let mut max_abs: i32 = 0;
            for pair in data.as_chunks::<2>().0 {
                let sample = i16::from_le_bytes([pair[0], pair[1]]) as i32;
                let a = sample.abs();
                if a > max_abs {
                    max_abs = a;
                    if max_abs >= 50 {
                        // >= 0.00153 full-scale → real audio present
                        return false;
                    }
                }
            }
            return true;
        }
        pos = pos.saturating_add(chunk_len + (chunk_len % 2));
    }
    false
}

/// Extracts clean comma-separated Fachglossar hotwords from the rolling STT vocabulary prompt
/// (dropping conversational tail sentences so CrispASR hotword boosting stays surgical).
pub fn extract_nemotron_hotwords(vocabulary_prompt: &str) -> String {
    let trimmed = vocabulary_prompt.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    // Strip our standard German/English prompt prefix if present
    let body = trimmed
        .strip_prefix("Fachbegriffe & Eigennamen:")
        .or_else(|| trimmed.strip_prefix("Fachglossar:"))
        .or_else(|| trimmed.strip_prefix("Vocabulary:"))
        .unwrap_or(trimmed);
    // Stop at the first sentence terminator separating glossary terms from the rolling tail
    let glossary_part = body.split('.').next().unwrap_or(body);
    let mut terms: Vec<String> = Vec::new();
    for raw in glossary_part.split(',') {
        let clean = raw
            .trim()
            .trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | ':' | '(' | ')'));
        if clean.len() < 2 || clean.len() > 48 {
            continue;
        }
        if clean.split_whitespace().count() > 4 {
            continue;
        }
        if !terms.iter().any(|t| t.eq_ignore_ascii_case(clean)) {
            terms.push(clean.to_string());
            if terms.len() >= 24 {
                break;
            }
        }
    }
    terms.join(", ")
}

/// A free port for one server process. With a fixed port, a server left over from an earlier app
/// start kept answering (several processes can share a port) and the new one was never asked.
fn free_local_port() -> Result<u16> {
    Ok(std::net::TcpListener::bind(("127.0.0.1", 0))?
        .local_addr()?
        .port())
}

/// Process ids of our `crispasr` servers whose parent is in `parents`, from
/// `ps -axo pid=,ppid=,command=`.
fn crispasr_server_pids(ps_output: &str, models_dir: &Path, parents: &[u32]) -> Vec<u32> {
    let models_dir = models_dir.display().to_string();
    ps_output
        .lines()
        .filter_map(|line| {
            let (pid, rest) = line.trim_start().split_once(char::is_whitespace)?;
            let (ppid, command) = rest.trim_start().split_once(char::is_whitespace)?;
            let ours = command.contains("crispasr --server ") && command.contains(&models_dir);
            (ours && parents.contains(&ppid.parse().ok()?)).then(|| pid.parse().ok())?
        })
        .collect()
}

fn kill_crispasr_servers_of(parents: &[u32]) {
    let Ok(ps) = std::process::Command::new("/bin/ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
    else {
        return;
    };
    let listing = String::from_utf8_lossy(&ps.stdout);
    for pid in crispasr_server_pids(&listing, &nemotron_models_directory(), parents) {
        tracing::warn!("Stopping left-over crispasr server (pid {pid})");
        let _ = std::process::Command::new("/bin/kill")
            .args(["-9", &pid.to_string()])
            .status();
    }
}

/// Stops servers that outlived a crashed or killed app (their parent is launchd, pid 1). Each one
/// holds the whole model in memory. Servers of a running app are never touched.
pub fn kill_orphaned_crispasr_servers() {
    kill_crispasr_servers_of(&[1]);
}

/// For app exit, when `stop_crispasr_server` cannot get the lock because a model is still loading.
pub fn kill_own_crispasr_servers() {
    kill_crispasr_servers_of(&[std::process::id()]);
}

/// Gracefully shuts down the persistent local `crispasr` server when idle or switching models.
pub async fn stop_crispasr_server() {
    let mut guard = crispasr_server_lock().lock().await;
    if let Some(mut proc) = guard.take() {
        let _ = proc.child.kill().await;
    }
}

/// Shuts down the persistent local `crispasr` Metal server if it has been idle for at least
/// `max_idle`, freeing Unified Memory / VRAM and letting the Apple Silicon GPU sleep deeply.
/// Returns `true` if a running server process was stopped.
pub async fn stop_crispasr_server_if_idle(max_idle: std::time::Duration) -> bool {
    let mut guard = crispasr_server_lock().lock().await;
    let should_stop = match guard.as_mut() {
        Some(proc) => {
            let alive = matches!(proc.child.try_wait(), Ok(None));
            !alive || (proc.ready && proc.last_used_at.elapsed() >= max_idle)
        }
        None => false,
    };
    if should_stop {
        if let Some(mut proc) = guard.take() {
            let _ = proc.child.kill().await;
            return true;
        }
    }
    false
}

/// Ensures `crispasr --server --backend <backend>` stays warm in Apple Metal across live chunks.
async fn ensure_crispasr_server_running(
    http: &reqwest::Client,
    crispasr_bin: &Path,
    backend: &str,
    model_path: &Path,
    server_lang: &str,
    disable_lid: bool,
) -> Result<String> {
    let mut guard = crispasr_server_lock().lock().await;
    let transcribe_url = |port: u16| format!("http://127.0.0.1:{port}/v1/audio/transcriptions");

    let mut running_port = None;
    if let Some(ref mut proc) = *guard {
        let alive = matches!(proc.child.try_wait(), Ok(None));
        if alive
            && proc.backend == backend
            && proc.model_path == model_path
            && proc.language == server_lang
        {
            proc.last_used_at = std::time::Instant::now();
            if proc.ready {
                return Ok(transcribe_url(proc.port));
            }
            // Prior caller (e.g. live dictation preview) was aborted mid-load: keep waiting on
            // the same warm process instead of returning early with 503 or spawning a duplicate!
            running_port = Some(proc.port);
        } else {
            let _ = proc.child.kill().await;
            *guard = None;
        }
    }

    let port = if let Some(port) = running_port {
        port
    } else {
        let port = free_local_port()?;
        let model_arg = model_path.display().to_string();
        let port_arg = port.to_string();
        let mut args: Vec<&str> = vec![
            "--server",
            "--backend",
            backend,
            "-m",
            &model_arg,
            "--host",
            "127.0.0.1",
            "--port",
            &port_arg,
            "-t",
            "4",
            "-l",
            server_lang,
        ];
        if disable_lid {
            args.push("--lid-backend");
            args.push("off");
        }
        let child = Command::new(crispasr_bin)
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;

        *guard = Some(CrispasrServerProc {
            backend: backend.to_string(),
            model_path: model_path.to_path_buf(),
            language: server_lang.to_string(),
            port,
            ready: false,
            last_used_at: std::time::Instant::now(),
            child,
        });
        port
    };
    let health_url = format!("http://127.0.0.1:{port}/health");

    // Wait up to 60s for larger models or 35s for 0.6B Metal models (load + shader compile + warmup)
    let max_polls: usize = if matches!(
        backend,
        "cohere"
            | "cohere_v2"
            | "voxtral"
            | "voxtral4b"
            | "qwen3"
            | "granite"
            | "canary"
            | "canary-qwen"
    ) {
        240
    } else {
        140
    };
    for _ in 0..max_polls {
        if let Ok(resp) = http
            .get(&health_url)
            .timeout(std::time::Duration::from_millis(500))
            .send()
            .await
        {
            if resp.status().is_success() {
                if let Some(ref mut proc) = *guard {
                    proc.ready = true;
                    proc.last_used_at = std::time::Instant::now();
                }
                return Ok(transcribe_url(port));
            }
        }
        if let Some(ref mut proc) = *guard {
            if !matches!(proc.child.try_wait(), Ok(None)) {
                *guard = None;
                bail!("crispasr {backend} server exited unexpectedly during model load");
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
    }

    if let Some(mut proc) = guard.take() {
        let _ = proc.child.kill().await;
    }
    bail!("Timed out waiting for crispasr {backend} server to load model")
}

/// Lists available local Apple-Metal CrispASR GGUF models (built-in, cached remote catalog, and custom imports).
pub fn list_nemotron_models() -> Vec<WhisperModelInfo> {
    let dir = nemotron_models_directory();
    crate::stt_catalog::merged_crispasr_specs()
        .into_iter()
        .map(|spec| crate::stt_catalog::spec_to_whisper_model_info(&dir, &spec))
        .collect()
}

const MAX_ASR_MODEL_BYTES: u64 = 4 * 1024 * 1024 * 1024; // 4 GiB
const WHISPER_GGML_MAGICS: &[&[u8]] = &[b"tjgg", b"lmgg", b"fmgg", b"GGUF"];

pub(crate) fn verify_downloaded_model_file(
    path: &Path,
    allowed_magics: &[&[u8]],
) -> Result<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path)?;
    let mut header = [0u8; 4];
    file.read_exact(&mut header)
        .map_err(|err| anyhow::anyhow!("Heruntergeladene Modelldatei ist unvollständig ({err})"))?;
    if !allowed_magics.iter().any(|m| m.len() == 4 && header == *m) {
        bail!("Ungültige Modell-Header-Signatur: erwartet GGUF/GGML-Binary");
    }

    let mut hasher = Sha256::new();
    hasher.update(header);
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

pub async fn download_nemotron_model(
    http: &reqwest::Client,
    model_id: &str,
    events: &EventBus,
) -> Result<WhisperModelInfo> {
    let spec = crate::stt_catalog::merged_crispasr_specs()
        .into_iter()
        .find(|s| s.id == model_id)
        .ok_or_else(|| anyhow::anyhow!("Unknown local CrispASR model '{model_id}'"))?;

    let dir = nemotron_models_directory();
    let target = crate::stt_catalog::spec_to_whisper_model_info(&dir, &spec);
    if !target.backend_supported {
        bail!(
            "Das Modell '{}' benötigt das CrispASR-Backend '{}', das in der installierten crispASR-Version noch nicht enthalten ist.",
            spec.name,
            spec.backend
        );
    }
    let validated_url =
        crate::stt_catalog::normalize_and_validate_gguf_download_url(&spec.download_url)?;

    tokio::fs::create_dir_all(&dir).await?;
    let dest = dir.join(format!("{model_id}.gguf"));
    let tmp = dir.join(format!(
        "{model_id}.{}.gguf.part",
        uuid::Uuid::new_v4().simple()
    ));

    let dl_res: Result<()> = async {
        let resp = http
            .get(&validated_url)
            .timeout(std::time::Duration::from_secs(1800))
            .send()
            .await?
            .error_for_status()?;
        if resp.url().scheme() != "https" {
            bail!("Unsicheres Redirect-Ziel beim Modell-Download (nur HTTPS erlaubt)");
        }

        let total = resp
            .content_length()
            .unwrap_or((target.size_mb as u64) * 1024 * 1024);
        let mut stream = resp.bytes_stream();
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 0;

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_ASR_MODEL_BYTES {
                bail!("Downloaded local ASR model exceeds 4 GiB safety limit");
            }
            file.write_all(&chunk).await?;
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
        if downloaded < 1_000_000 {
            bail!("Downloaded local ASR GGUF file is unexpectedly small ({downloaded} bytes)");
        }
        let actual_sha256 = verify_downloaded_model_file(&tmp, &[b"GGUF"])?;
        if let Some(expected_sha256) = spec.sha256.as_deref() {
            if !actual_sha256.eq_ignore_ascii_case(expected_sha256) {
                bail!(
                    "SHA-256-Prüfsumme für '{}' stimmt nicht überein (erwartet {}, erhalten {})",
                    model_id,
                    expected_sha256,
                    actual_sha256
                );
            }
        }
        tokio::fs::rename(&tmp, &dest).await?;
        Ok(())
    }
    .await;

    if let Err(err) = dl_res {
        let _ = tokio::fs::remove_file(&tmp).await;
        events.publish(BacktextEvent::ModelDownloadProgress {
            model_id: model_id.to_string(),
            progress_pct: 0,
            installed: false,
            error: Some(err.to_string()),
        });
        return Err(err);
    }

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

pub(crate) fn delete_nemotron_model_in_dir(dir: &Path, model_id: &str) -> Result<()> {
    let clean_id = crate::stt_catalog::validate_model_id(model_id)?;
    if crate::stt_catalog::remove_custom_gguf_model_in_dir(dir, &clean_id).is_ok() {
        return Ok(());
    }
    let model_file = dir.join(format!("{clean_id}.gguf"));
    if !model_file.exists() {
        bail!("Lokales Modell '{clean_id}' ist nicht installiert");
    }
    std::fs::remove_file(&model_file)?;
    Ok(())
}

/// Deletes an installed local CrispASR GGUF model file from disk (and custom catalog entry if custom),
/// stopping any running local `crispasr` server first so no stale Metal process remains open.
pub async fn delete_nemotron_model(model_id: &str) -> Result<Vec<WhisperModelInfo>> {
    let clean_id = crate::stt_catalog::validate_model_id(model_id)?;
    stop_crispasr_server().await;
    let dir = nemotron_models_directory();
    delete_nemotron_model_in_dir(&dir, &clean_id)?;
    Ok(list_nemotron_models())
}

/// Returns `(ready, human_status)` describing which live STT engine will transcribe recorded audio.
pub fn stt_readiness_status(settings: &AiProviderSettings, vault: &SecretVault) -> (bool, String) {
    let post_suffix = if settings.llm_transcript_polish {
        " + KI-Transkript-Korrektur"
    } else {
        ""
    };

    match settings.stt_provider.as_str() {
        "openrouter_nemotron" if vault.has_secret(KEY_OPENROUTER) => {
            return (
                true,
                format!("OpenRouter: Nemotron 3.5 Transcribe (30B){post_suffix}"),
            );
        }
        "local_nemotron" | "local_whisper" => {
            let spec = find_crispasr_model_spec(&settings.nemotron_model_id);
            let bin_ok = detect_crispasr_binary_path().is_some();
            let model_path = nemotron_models_directory().join(format!("{}.gguf", spec.id));
            let model_ok = model_path.exists()
                && std::fs::metadata(&model_path)
                    .map(|m| m.len() >= 1_000_000)
                    .unwrap_or(false);
            if bin_ok && model_ok {
                return (
                    true,
                    format!(
                        "Lokal: {} (Apple Metal · Warm-Server){}",
                        spec.short_label, post_suffix
                    ),
                );
            }
        }
        "deepgram" if vault.has_secret(KEY_DEEPGRAM) => {
            return (
                true,
                format!("Deepgram Nova-3 (Live + Diarisierung){post_suffix}"),
            );
        }
        "openai_audio" if vault.has_secret(KEY_OPENAI) => {
            return (true, format!("OpenAI Whisper{post_suffix}"));
        }
        "groq_whisper" if vault.has_secret(KEY_GROQ) => {
            return (true, format!("Groq Whisper Large-v3-Turbo{post_suffix}"));
        }
        _ => {}
    }

    if vault.has_secret(KEY_OPENROUTER) {
        return (
            true,
            "OpenRouter: Nemotron 3.5 Transcribe (30B · Fallback)".into(),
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

    let spec = find_crispasr_model_spec(&settings.nemotron_model_id);
    if detect_crispasr_binary_path().is_some() {
        return (
            false,
            format!(
                "Audio wird mitgeschnitten · Lade in Einstellungen → Spracherkennung {} (oder hinterlege OpenRouter/Deepgram/OpenAI/Groq).",
                spec.short_label
            ),
        );
    }

    (
        false,
        format!(
            "Audio wird lokal gespeichert · Für Live-Transkription bitte {} in Einstellungen → Spracherkennung laden oder einen Cloud-STT-Key hinterlegen.",
            spec.short_label
        ),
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
                backend: Some("whisper".to_string()),
                source: Some("builtin".to_string()),
                backend_supported: true,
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
    let tmp = dir.join(format!(
        "{model_id}.{}.bin.part",
        uuid::Uuid::new_v4().simple()
    ));

    let dl_res: Result<()> = async {
        let resp = http
            .get(&target.download_url)
            .timeout(std::time::Duration::from_secs(600))
            .send()
            .await?
            .error_for_status()?;

        let total = resp
            .content_length()
            .unwrap_or((target.size_mb as u64) * 1024 * 1024);
        let mut stream = resp.bytes_stream();
        let mut file = tokio::fs::File::create(&tmp).await?;
        let mut downloaded: u64 = 0;
        let mut last_pct: u8 = 0;

        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res?;
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if downloaded > MAX_ASR_MODEL_BYTES {
                bail!("Downloaded Whisper model exceeds 4 GiB safety limit");
            }
            file.write_all(&chunk).await?;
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
        if downloaded < 1_000_000 {
            bail!("Downloaded Whisper file is unexpectedly small ({downloaded} bytes)");
        }
        let _sha = verify_downloaded_model_file(&tmp, WHISPER_GGML_MAGICS)?;
        tokio::fs::rename(&tmp, &dest).await?;
        Ok(())
    }
    .await;

    if let Err(err) = dl_res {
        let _ = tokio::fs::remove_file(&tmp).await;
        events.publish(BacktextEvent::ModelDownloadProgress {
            model_id: model_id.to_string(),
            progress_pct: 0,
            installed: false,
            error: Some(err.to_string()),
        });
        return Err(err);
    }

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
/// - `openrouter_nemotron`: OpenRouter `nvidia/nemotron-3.5-transcribe` (30B-A4B MoE)
/// - `local_nemotron`: Local Apple Metal `crispasr` + NVIDIA Nemotron 3.5 ASR Streaming 0.6B GGUF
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
    let run = SttRun::new(false);
    let answer = run
        .transcribe(
            http,
            wav_path,
            vocabulary_prompt,
            profile_lang_code,
            settings,
            vault,
        )
        .await;
    answer.map_err(|failure| {
        let err = failure.into_error();
        tracing::warn!("Speech recognition failed: {err:#}");
        err
    })
}

/// Like [`transcribe_wav_file`], but a missing file is an error too, and local requests get more
/// time for long audio. For file imports.
pub async fn transcribe_wav_file_strict(
    http: &reqwest::Client,
    wav_path: &Path,
    vocabulary_prompt: &str,
    profile_lang_code: &str,
    settings: &AiProviderSettings,
    vault: &SecretVault,
) -> Result<Vec<TranscribedUtterance>> {
    SttRun::new(true)
        .transcribe(
            http,
            wav_path,
            vocabulary_prompt,
            profile_lang_code,
            settings,
            vault,
        )
        .await
        .map_err(SttFailure::into_error)
}

enum SttFailure {
    /// No engine gave an answer; holds the last error of the local engine, if it was tried.
    NoAnswer(Option<anyhow::Error>),
    Provider(anyhow::Error),
}

impl From<anyhow::Error> for SttFailure {
    fn from(err: anyhow::Error) -> Self {
        Self::Provider(err)
    }
}

impl SttFailure {
    fn into_error(self) -> anyhow::Error {
        match self {
            Self::Provider(err) => err,
            Self::NoAnswer(Some(err)) => err.context("Die lokale Spracherkennung ist ausgefallen."),
            Self::NoAnswer(None) => anyhow::anyhow!("Die Spracherkennung ist nicht verfügbar."),
        }
    }
}

struct SttRun {
    crispasr_bin: Option<PathBuf>,
    models_dir: PathBuf,
    scale_timeout: bool,
}

impl SttRun {
    fn new(scale_timeout: bool) -> Self {
        Self {
            crispasr_bin: detect_crispasr_binary_path(),
            models_dir: nemotron_models_directory(),
            scale_timeout,
        }
    }

    async fn transcribe(
        &self,
        http: &reqwest::Client,
        wav_path: &Path,
        vocabulary_prompt: &str,
        profile_lang_code: &str,
        settings: &AiProviderSettings,
        vault: &SecretVault,
    ) -> Result<Vec<TranscribedUtterance>, SttFailure> {
        if !wav_path.exists() {
            return Err(SttFailure::NoAnswer(None));
        }
        let mut local_err = None;
        let language = resolve_stt_language(settings, profile_lang_code);

        match settings.stt_provider.as_str() {
            "openrouter_nemotron" => {
                if let Some(key) = vault.get_secret(KEY_OPENROUTER) {
                    let model = if settings.openrouter_stt_model.trim().is_empty() {
                        DEFAULT_OPENROUTER_NEMOTRON_MODEL
                    } else {
                        settings.openrouter_stt_model.trim()
                    };
                    return Ok(transcribe_openrouter(
                        http,
                        wav_path,
                        model,
                        vocabulary_prompt,
                        &language,
                        &key,
                    )
                    .await?);
                }
            }
            "local_nemotron" | "local_whisper" => {
                let spec = find_crispasr_model_spec(&settings.nemotron_model_id);
                let model_path = self.models_dir.join(format!("{}.gguf", spec.id));
                let server_lang =
                    resolve_crispasr_backend_language(&spec.backend, &language, profile_lang_code);
                if model_path.exists() {
                    if let Some(crispasr_bin) = self.crispasr_bin.as_deref() {
                        if let Ok(utts) = self
                            .transcribe_on_server(
                                http,
                                crispasr_bin,
                                &spec,
                                &model_path,
                                wav_path,
                                vocabulary_prompt,
                                &server_lang,
                            )
                            .await
                        {
                            return Ok(utts);
                        }
                        match transcribe_local_crispasr_cli(
                            crispasr_bin,
                            &spec.backend,
                            &model_path,
                            wav_path,
                            &server_lang,
                            spec.disable_lid,
                        )
                        .await
                        {
                            Ok(utts) => return Ok(utts),
                            Err(err) => local_err = Some(err),
                        }
                    }
                }
            }
            "deepgram" => {
                if let Some(key) = vault.get_secret(KEY_DEEPGRAM) {
                    return Ok(transcribe_deepgram(
                        http,
                        wav_path,
                        vocabulary_prompt,
                        &language,
                        &key,
                    )
                    .await?);
                }
            }
            "openai_audio" => {
                if let Some(key) = vault.get_secret(KEY_OPENAI) {
                    return Ok(transcribe_openai_compatible(
                        http,
                        "https://api.openai.com/v1/audio/transcriptions",
                        "whisper-1",
                        wav_path,
                        vocabulary_prompt,
                        &language,
                        &key,
                    )
                    .await?);
                }
            }
            "groq_whisper" => {
                if let Some(key) = vault.get_secret(KEY_GROQ) {
                    return Ok(transcribe_openai_compatible(
                        http,
                        "https://api.groq.com/openai/v1/audio/transcriptions",
                        "whisper-large-v3-turbo",
                        wav_path,
                        vocabulary_prompt,
                        &language,
                        &key,
                    )
                    .await?);
                }
            }
            _ => {}
        }

        // Fallback to any installed local High-Accuracy Metal (crispasr) model before cloud keys
        if let Some(crispasr_bin) = self.crispasr_bin.as_deref() {
            let spec = find_crispasr_model_spec(&settings.nemotron_model_id);
            let model_path = self.models_dir.join(format!("{}.gguf", spec.id));
            if model_path.exists() {
                let server_lang =
                    resolve_crispasr_backend_language(&spec.backend, &language, profile_lang_code);
                match self
                    .transcribe_on_server(
                        http,
                        crispasr_bin,
                        &spec,
                        &model_path,
                        wav_path,
                        vocabulary_prompt,
                        &server_lang,
                    )
                    .await
                {
                    Ok(utts) => return Ok(utts),
                    Err(err) => local_err = local_err.or(Some(err)),
                }
            }
        }

        // Opportunistic fallback if user stored OpenRouter / Deepgram / OpenAI keys
        if let Some(key) = vault.get_secret(KEY_OPENROUTER) {
            let model = if settings.openrouter_stt_model.trim().is_empty() {
                DEFAULT_OPENROUTER_NEMOTRON_MODEL
            } else {
                settings.openrouter_stt_model.trim()
            };
            return Ok(transcribe_openrouter(
                http,
                wav_path,
                model,
                vocabulary_prompt,
                &language,
                &key,
            )
            .await?);
        }
        if let Some(key) = vault.get_secret(KEY_DEEPGRAM) {
            return Ok(
                transcribe_deepgram(http, wav_path, vocabulary_prompt, &language, &key).await?,
            );
        }
        if let Some(key) = vault.get_secret(KEY_OPENAI) {
            return Ok(transcribe_openai_compatible(
                http,
                "https://api.openai.com/v1/audio/transcriptions",
                "whisper-1",
                wav_path,
                vocabulary_prompt,
                &language,
                &key,
            )
            .await?);
        }

        Err(SttFailure::NoAnswer(local_err))
    }

    #[allow(clippy::too_many_arguments)]
    async fn transcribe_on_server(
        &self,
        http: &reqwest::Client,
        crispasr_bin: &Path,
        spec: &crate::stt_catalog::DynamicCrispasrModelSpec,
        model_path: &Path,
        wav_path: &Path,
        vocabulary_prompt: &str,
        server_lang: &str,
    ) -> Result<Vec<TranscribedUtterance>> {
        let endpoint = ensure_crispasr_server_running(
            http,
            crispasr_bin,
            &spec.backend,
            model_path,
            server_lang,
            spec.disable_lid,
        )
        .await?;
        transcribe_via_crispasr_server(
            http,
            &endpoint,
            &spec.backend,
            wav_path,
            vocabulary_prompt,
            server_lang,
            spec.supports_hotwords,
            spec.disable_lid,
            self.scale_timeout,
        )
        .await
    }
}

/// Time a local request may take. Imported pieces are up to 60 s long, so with `scale` the limit
/// grows with the audio; live and dictation keep the fixed limits.
fn crispasr_timeout(backend: &str, audio_ms: u64, scale: bool) -> std::time::Duration {
    let base_secs = if matches!(
        backend,
        "cohere" | "cohere_v2" | "voxtral" | "voxtral4b" | "qwen3" | "granite" | "canary-qwen"
    ) {
        60
    } else {
        30
    };
    let secs = if scale {
        base_secs + base_secs * audio_ms.div_ceil(1000) / 15
    } else {
        base_secs
    };
    std::time::Duration::from_secs(secs)
}

const DEEPGRAM_MAX_KEYTERMS: usize = 50;

/// Extracts up to `max_terms` clean Deepgram `nova-3` keyterms (2..=50 Unicode chars,
/// max 6 words, case-insensitively deduplicated) from the shared STT vocabulary prompt.
pub fn extract_deepgram_keyterms(vocabulary_prompt: &str, max_terms: usize) -> Vec<String> {
    if max_terms == 0 {
        return Vec::new();
    }
    let trimmed = vocabulary_prompt.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }

    // Strip standard Backtext / custom glossary prefixes if present
    let body = trimmed
        .strip_prefix("Glossar & Teilnehmer:")
        .or_else(|| trimmed.strip_prefix("Fachbegriffe & Eigennamen:"))
        .or_else(|| trimmed.strip_prefix("Fachglossar:"))
        .or_else(|| trimmed.strip_prefix("Vocabulary:"))
        .unwrap_or(trimmed);

    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut terms: Vec<String> = Vec::new();
    for raw in body.split(',') {
        let mut hit_tail = false;
        let candidate = if let Some((before_nl, _)) = raw.split_once(".\n") {
            hit_tail = true;
            before_nl
        } else if let Some((before_dot, after_dot)) = raw.split_once(". ") {
            let prefix_clean = before_dot.trim().to_ascii_lowercase();
            let is_title_abbrev = matches!(
                prefix_clean.as_str(),
                "dr" | "prof" | "mr" | "mrs" | "ms" | "st" | "jr" | "sr"
            );
            if !is_title_abbrev && after_dot.split_whitespace().count() >= 2 {
                hit_tail = true;
                before_dot
            } else {
                raw
            }
        } else {
            raw
        };

        let clean = candidate
            .trim()
            .trim_end_matches('.')
            .trim_matches(|c: char| matches!(c, '"' | '\'' | ';' | ':' | '(' | ')'))
            .trim();
        let char_len = clean.chars().count();
        if (2..=50).contains(&char_len)
            && clean.split_whitespace().count() <= 6
            && seen.insert(clean.to_lowercase())
        {
            terms.push(clean.to_string());
            if terms.len() >= max_terms {
                break;
            }
        }
        if hit_tail {
            break;
        }
    }
    terms
}

fn percent_encode_query_value(input: &str) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(input.len());
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char);
            }
            _ => {
                let _ = write!(out, "%{byte:02X}");
            }
        }
    }
    out
}

/// Builds the Deepgram `nova-3` `/v1/listen` URL with language settings and up to 50
/// RFC 3986 percent-encoded `keyterm=...` query parameters.
pub fn build_deepgram_listen_url(language: &str, vocabulary_prompt: &str) -> String {
    let lang_param = if language == "auto" {
        "detect_language=true".to_string()
    } else {
        format!("language={}", percent_encode_query_value(language))
    };
    let mut url = format!(
        "https://api.deepgram.com/v1/listen?model=nova-3&smart_format=true&punctuate=true&diarize=true&utterances=true&{lang_param}"
    );
    for term in extract_deepgram_keyterms(vocabulary_prompt, DEEPGRAM_MAX_KEYTERMS) {
        url.push_str("&keyterm=");
        url.push_str(&percent_encode_query_value(&term));
    }
    url
}

async fn transcribe_deepgram(
    http: &reqwest::Client,
    wav_path: &Path,
    vocabulary_prompt: &str,
    language: &str,
    api_key: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let bytes = tokio::fs::read(wav_path).await?;
    let url = build_deepgram_listen_url(language, vocabulary_prompt);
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
            let text = normalize_transcript_punctuation(&strip_leading_orphan_punctuation(
                u["transcript"].as_str().unwrap_or(""),
            ));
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
    Ok(parse_verbose_json_utterances(&v, 5_000))
}

/// Parses OpenAI/OpenRouter/CrispASR `verbose_json` or minimal `json` (`{ "text": "..." }`)
/// transcription payloads into clean, sentence-split [`TranscribedUtterance`] entries.
pub fn parse_verbose_json_utterances(
    v: &serde_json::Value,
    fallback_duration_ms: u64,
) -> Vec<TranscribedUtterance> {
    let mut out = Vec::new();
    let effective_dur = v["duration"]
        .as_f64()
        .map(|s| (s.max(0.5) * 1000.0) as u64)
        .unwrap_or_else(|| fallback_duration_ms.max(1_000));

    if let Some(segs) = v["segments"].as_array() {
        if !segs.is_empty() {
            for seg in segs {
                if seg["no_speech_prob"].as_f64().unwrap_or(0.0) > 0.72 {
                    continue;
                }
                if split_whisper_segment_with_words(seg, &mut out) {
                    continue;
                }
                let raw_text = seg["text"].as_str().unwrap_or("");
                let start_ms = (seg["start"].as_f64().unwrap_or(0.0).max(0.0) * 1000.0) as u64;
                let end_ms = (seg["end"]
                    .as_f64()
                    .unwrap_or((start_ms as f64 / 1000.0) + 1.5)
                    .max(0.0)
                    * 1000.0) as u64;
                let before_len = out.len();
                push_or_stitch_whisper_segment(&mut out, raw_text, start_ms, end_ms, 0.95);
                if out.len() > before_len {
                    if let Some(spk) = seg["speaker"].as_str().filter(|s| !s.trim().is_empty()) {
                        if let Some(last) = out.last_mut() {
                            last.speaker_hint = Some(spk.trim().to_string());
                        }
                    }
                }
            }
            return split_utterances_into_sentences(out);
        }
    }

    // Some providers return top-level `words` without `segments`
    if v["words"].as_array().map(|a| a.len() >= 2).unwrap_or(false)
        && split_whisper_segment_with_words(v, &mut out)
    {
        return split_utterances_into_sentences(out);
    }

    if let Some(text) = v["text"].as_str() {
        push_or_stitch_whisper_segment(&mut out, text, 0, effective_dur, 0.95);
    }
    split_utterances_into_sentences(out)
}

/// Encodes normalized mono f32 PCM samples (`-1.0..=1.0`) directly into standard 16-bit PCM RIFF WAV
/// bytes in memory (zero temporary files on disk).
pub fn encode_wav_pcm16_bytes(sample_rate: u32, samples: &[f32]) -> Vec<u8> {
    let sr = sample_rate.max(8_000);
    let data_len = (samples.len() * 2) as u32;
    let riff_len = 36u32.saturating_add(data_len);
    let byte_rate = sr.saturating_mul(2);
    let mut buf = Vec::with_capacity(44 + samples.len() * 2);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_len.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM
    buf.extend_from_slice(&1u16.to_le_bytes()); // Mono
    buf.extend_from_slice(&sr.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes()); // Block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // Bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());
    for &s in samples {
        let clamped = (s.clamp(-1.0, 1.0) * 32767.0).round() as i16;
        buf.extend_from_slice(&clamped.to_le_bytes());
    }
    buf
}

fn estimate_wav_duration_ms(wav_bytes: &[u8]) -> u64 {
    if wav_bytes.len() >= 44 && &wav_bytes[0..4] == b"RIFF" && &wav_bytes[8..12] == b"WAVE" {
        let byte_rate =
            u32::from_le_bytes([wav_bytes[28], wav_bytes[29], wav_bytes[30], wav_bytes[31]]) as u64;
        let pcm_bytes = wav_bytes.len().saturating_sub(44) as u64;
        if let Some(ms) = pcm_bytes.saturating_mul(1000).checked_div(byte_rate) {
            return ms.max(1_000);
        }
    }
    5_000
}

/// Builds the JSON payload for OpenRouter's `POST /api/v1/audio/transcriptions` endpoint
/// (`nvidia/nemotron-3.5-transcribe` and compatible OpenRouter audio STT models).
pub fn build_openrouter_stt_payload(
    model: &str,
    wav_bytes: &[u8],
    language: &str,
    prompt: &str,
    verbose: bool,
) -> serde_json::Value {
    let mut obj = serde_json::Map::new();
    obj.insert("model".into(), serde_json::Value::String(model.to_string()));
    obj.insert(
        "input_audio".into(),
        serde_json::json!({
            "data": BASE64_STANDARD.encode(wav_bytes),
            "format": "wav",
        }),
    );
    if language != "auto" && !language.trim().is_empty() {
        obj.insert(
            "language".into(),
            serde_json::Value::String(language.trim().to_string()),
        );
    }
    if verbose {
        obj.insert(
            "response_format".into(),
            serde_json::Value::String("verbose_json".to_string()),
        );
        obj.insert(
            "timestamp_granularities".into(),
            serde_json::json!(["segment"]),
        );
        let trimmed_prompt = prompt.trim();
        if !trimmed_prompt.is_empty() {
            let capped: String = trimmed_prompt.chars().take(720).collect();
            obj.insert("prompt".into(), serde_json::Value::String(capped));
        }
    }
    serde_json::Value::Object(obj)
}

async fn transcribe_openrouter_bytes(
    http: &reqwest::Client,
    wav_bytes: &[u8],
    duration_ms: u64,
    model: &str,
    vocabulary_prompt: &str,
    language: &str,
    api_key: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let payload = build_openrouter_stt_payload(model, wav_bytes, language, vocabulary_prompt, true);
    let resp = http
        .post(OPENROUTER_STT_URL)
        .bearer_auth(api_key)
        .header("HTTP-Referer", "https://github.com/LukaAsceric/backtext")
        .header("X-Title", "backtext")
        .json(&payload)
        .timeout(std::time::Duration::from_secs(90))
        .send()
        .await?;

    // OpenRouter notes some routed upstream providers reject optional parameters (`verbose_json`,
    // `timestamp_granularities`, or `prompt`) with HTTP 400. Automatically retry with the minimal
    // guaranteed payload `{ model, input_audio, language? }` so transcription stays rock-solid!
    let final_resp = if resp.status() == reqwest::StatusCode::BAD_REQUEST {
        let minimal =
            build_openrouter_stt_payload(model, wav_bytes, language, vocabulary_prompt, false);
        http.post(OPENROUTER_STT_URL)
            .bearer_auth(api_key)
            .header("HTTP-Referer", "https://github.com/LukaAsceric/backtext")
            .header("X-Title", "backtext")
            .json(&minimal)
            .timeout(std::time::Duration::from_secs(90))
            .send()
            .await?
            .error_for_status()?
    } else {
        resp.error_for_status()?
    };

    let v: serde_json::Value = final_resp.json().await?;
    Ok(parse_verbose_json_utterances(&v, duration_ms))
}

async fn transcribe_openrouter(
    http: &reqwest::Client,
    wav_path: &Path,
    model: &str,
    vocabulary_prompt: &str,
    language: &str,
    api_key: &str,
) -> Result<Vec<TranscribedUtterance>> {
    let bytes = tokio::fs::read(wav_path).await?;
    let dur_ms = estimate_wav_duration_ms(&bytes);
    transcribe_openrouter_bytes(
        http,
        &bytes,
        dur_ms,
        model,
        vocabulary_prompt,
        language,
        api_key,
    )
    .await
}

/// Post-recording studio-grade re-transcription pass via OpenRouter `nvidia/nemotron-3.5-transcribe`
/// (30B-A4B MoE). Slices full-meeting PCM into clean 4-minute WAV segments (~7.7 MB raw / ~10.2 MB
/// base64 each to stay well beneath HTTP payload limits), skips silent slices, passes the user's
/// Fachglossar + rolling context tail, and rebases every utterance to exact recording-wide offsets.
pub async fn transcribe_pcm_slices_via_openrouter(
    http: &reqwest::Client,
    samples: &[f32],
    sample_rate: u32,
    vocabulary_prompt: &str,
    profile_lang_code: &str,
    settings: &AiProviderSettings,
    vault: &SecretVault,
) -> Result<Vec<TranscribedUtterance>> {
    let Some(api_key) = vault.get_secret(KEY_OPENROUTER) else {
        bail!("OpenRouter API key not configured");
    };
    let sr = sample_rate.max(8_000) as usize;
    if samples.len() < sr {
        return Ok(Vec::new());
    }
    let language = resolve_stt_language(settings, profile_lang_code);
    let model = if settings.openrouter_stt_model.trim().is_empty() {
        DEFAULT_OPENROUTER_NEMOTRON_MODEL
    } else {
        settings.openrouter_stt_model.trim()
    };

    let slice_samples = sr * 240; // 4-minute slices -> rich context & safe JSON payload size
    let total_dur_ms = ((samples.len() as u64).saturating_mul(1000)) / (sr as u64);
    let mut all_utts: Vec<TranscribedUtterance> = Vec::new();
    let mut rolling_tail = String::new();

    let mut offset = 0usize;
    while offset < samples.len() {
        let end = (offset + slice_samples).min(samples.len());
        let slice = &samples[offset..end];
        let slice_offset_ms = ((offset as u64).saturating_mul(1000)) / (sr as u64);
        let slice_dur_ms = ((slice.len() as u64).saturating_mul(1000)) / (sr as u64);

        // Skip pure-silence slices (e.g. muted periods or echo-gated mic stretches)
        let energy: f64 = slice.iter().map(|&s| (s as f64) * (s as f64)).sum();
        let rms = (energy / (slice.len().max(1) as f64)).sqrt();
        if rms >= 0.0025 && slice_dur_ms >= 500 {
            let wav_bytes = encode_wav_pcm16_bytes(sr as u32, slice);
            let combined_prompt = if rolling_tail.is_empty() {
                vocabulary_prompt.to_string()
            } else if vocabulary_prompt.trim().is_empty() {
                rolling_tail.clone()
            } else {
                format!("{vocabulary_prompt} {rolling_tail}")
            };

            let slice_utts = transcribe_openrouter_bytes(
                http,
                &wav_bytes,
                slice_dur_ms,
                model,
                &combined_prompt,
                &language,
                &api_key,
            )
            .await?;

            for mut u in slice_utts {
                u.start_ms = slice_offset_ms.saturating_add(u.start_ms).min(total_dur_ms);
                u.end_ms = slice_offset_ms
                    .saturating_add(u.end_ms)
                    .max(u.start_ms + 300)
                    .min(total_dur_ms.max(u.start_ms + 300));
                if !u.text.trim().is_empty() {
                    let tail_chars: Vec<char> = u.text.trim().chars().collect();
                    rolling_tail = if tail_chars.len() > 140 {
                        tail_chars[tail_chars.len() - 140..].iter().collect()
                    } else {
                        u.text.trim().to_string()
                    };
                    all_utts.push(u);
                }
            }
        }
        offset = end;
    }

    Ok(all_utts)
}

#[allow(clippy::too_many_arguments)]
async fn transcribe_via_crispasr_server(
    http: &reqwest::Client,
    endpoint: &str,
    backend: &str,
    wav_path: &Path,
    vocabulary_prompt: &str,
    server_lang: &str,
    supports_hotwords: bool,
    disable_lid: bool,
    scale_timeout: bool,
) -> Result<Vec<TranscribedUtterance>> {
    let bytes = tokio::fs::read(wav_path).await?;
    // Guard against Cohere hallucinating filler text on pure digital silence
    if matches!(backend, "cohere" | "cohere_v2") && wav_pcm16_is_near_silent(&bytes) {
        return Ok(Vec::new());
    }
    let dur_ms = estimate_wav_duration_ms(&bytes);
    let file_part = reqwest::multipart::Part::bytes(bytes)
        .file_name("chunk.wav")
        .mime_str("audio/wav")?;

    let mut form = reqwest::multipart::Form::new()
        .part("file", file_part)
        .text("temperature", "0.0")
        .text("response_format", "verbose_json")
        .text("timestamp_granularities[]", "segment")
        .text("timestamp_granularities[]", "word");
    if disable_lid {
        form = form.text("lid_backend", "off");
    }
    if server_lang != "auto" {
        form = form.text("language", server_lang.to_string());
    }
    if supports_hotwords {
        let hotwords = extract_nemotron_hotwords(vocabulary_prompt);
        if !hotwords.is_empty() {
            form = form.text("hotwords", hotwords);
        }
    }

    let resp = http
        .post(endpoint)
        .multipart(form)
        .timeout(crispasr_timeout(backend, dur_ms, scale_timeout))
        .send()
        .await?
        .error_for_status()?;

    let v: serde_json::Value = resp.json().await?;
    Ok(parse_verbose_json_utterances(&v, dur_ms))
}

async fn transcribe_local_crispasr_cli(
    crispasr_bin: &Path,
    backend: &str,
    model_path: &Path,
    wav_path: &Path,
    server_lang: &str,
    disable_lid: bool,
) -> Result<Vec<TranscribedUtterance>> {
    if matches!(backend, "cohere" | "cohere_v2") {
        if let Ok(bytes) = tokio::fs::read(wav_path).await {
            if wav_pcm16_is_near_silent(&bytes) {
                return Ok(Vec::new());
            }
        }
    }
    let out_prefix = wav_path.with_extension("crispasr");
    let model_arg = model_path.display().to_string();
    let wav_arg = wav_path.display().to_string();
    let out_arg = out_prefix.display().to_string();
    let mut args: Vec<&str> = vec![
        "--backend",
        backend,
        "-m",
        &model_arg,
        "-f",
        &wav_arg,
        "-t",
        "4",
        "-l",
        server_lang,
        "-oj",
        "-of",
        &out_arg,
    ];
    if disable_lid {
        args.push("--lid-backend");
        args.push("off");
    }
    let status = Command::new(crispasr_bin).args(&args).output().await?;

    if !status.status.success() {
        bail!(
            "crispasr {backend} failed: {}",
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
            push_or_stitch_whisper_segment(&mut out, raw_text, start_ms, end_ms, 0.95);
        }
        return Ok(split_utterances_into_sentences(out));
    }
    Ok(parse_verbose_json_utterances(&parsed, 5_000))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_local_engine_differs_from_audio_without_speech() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("bt_stt_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        std::fs::write(&wav, [0u8; 64]).unwrap();
        let settings = AiProviderSettings {
            stt_provider: "local_nemotron".into(),
            ..Default::default()
        };
        let spec = find_crispasr_model_spec(&settings.nemotron_model_id);
        std::fs::write(dir.join(format!("{}.gguf", spec.id)), "model").unwrap();
        let script = |name: &str, body: &str| {
            let path = dir.join(name);
            std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
            path
        };
        // The server mode never starts; only the one-shot call can answer.
        let broken = script("broken", "echo 'metal crashed' >&2; exit 3");
        let silent = script(
            "silent",
            "[ \"$1\" = --server ] && exit 1\nwhile [ \"$1\" != -of ]; do shift; done\n\
             echo '{\"transcription\":[]}' > \"$2.json\"",
        );
        let vault = SecretVault::open_ephemeral();
        let http = reqwest::Client::new();
        let transcribe = |bin: Option<PathBuf>, wav: PathBuf| {
            let run = SttRun {
                crispasr_bin: bin,
                models_dir: dir.clone(),
                scale_timeout: true,
            };
            let (http, settings, vault) = (&http, &settings, &vault);
            async move {
                run.transcribe(http, &wav, "", "de", settings, vault)
                    .await
                    .map_err(|err| format!("{:#}", err.into_error()))
            }
        };

        let err = transcribe(Some(broken), wav.clone()).await.unwrap_err();
        assert!(err.contains("lokale Spracherkennung"), "{err}");
        assert!(err.contains("metal crashed"), "the cause is kept: {err}");
        assert!(transcribe(Some(silent), wav.clone())
            .await
            .unwrap()
            .is_empty());
        assert!(transcribe(None, wav).await.is_err());
        assert!(transcribe(None, dir.join("missing.wav")).await.is_err());

        // Live and dictation skip a missing file.
        let missing = dir.join("missing.wav");
        let live = transcribe_wav_file(&http, &missing, "", "de", &settings, &vault).await;
        assert!(live.unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Regression: servers left over from earlier app starts sat on the fixed port and answered
    /// every request with nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_left_over_server_on_the_old_port_is_never_asked() {
        use std::os::unix::fs::PermissionsExt;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let old = tokio::net::TcpListener::bind(("127.0.0.1", 39423))
            .await
            .unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = old.accept().await {
                let _ = socket.read(&mut [0u8; 4096]).await;
                let _ = socket
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 11\r\nconnection: close\r\n\r\n{\"text\":\"\"}")
                    .await;
            }
        });
        let dir = std::env::temp_dir().join(format!("bt_old_{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let wav = dir.join("a.wav");
        // Not silent, otherwise the engine is not asked at all.
        std::fs::write(&wav, encode_wav_pcm16_bytes(16_000, &[0.5; 16_000])).unwrap();
        let settings = AiProviderSettings {
            stt_provider: "local_nemotron".into(),
            ..Default::default()
        };
        let spec = find_crispasr_model_spec(&settings.nemotron_model_id);
        std::fs::write(dir.join(format!("{}.gguf", spec.id)), "model").unwrap();
        let bin = dir.join("engine");
        std::fs::write(
            &bin,
            "#!/bin/sh\n[ \"$1\" = --server ] && { sleep 2; exit 1; }\nwhile [ \"$1\" != -of ]; do shift; done\n\
             echo '{\"transcription\":[{\"text\":\"Guten Morgen\",\"offsets\":{\"from\":0,\"to\":900}}]}' > \"$2.json\"\n",
        )
        .unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let run = SttRun {
            crispasr_bin: Some(bin),
            models_dir: dir.clone(),
            scale_timeout: false,
        };
        let vault = SecretVault::open_ephemeral();
        let heard = run
            .transcribe(&reqwest::Client::new(), &wav, "", "de", &settings, &vault)
            .await
            .map_err(SttFailure::into_error)
            .unwrap();
        assert_eq!(heard.len(), 1);
        assert!(heard[0].text.contains("Guten Morgen"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_our_servers_of_the_given_parents_are_stopped() {
        let ps = "\
 9646     1 /Applications/backtext.app/Contents/MacOS/crispasr --server -m /Users/a/models/x.gguf --port 39423
10800   500 /Applications/backtext.app/Contents/MacOS/crispasr --server -m /Users/a/models/x.gguf --port 50123
10801     1 /opt/homebrew/bin/crispasr --server -m /Users/a/other/x.gguf
10802     1 /Applications/backtext.app/Contents/MacOS/crispasr -m /Users/a/models/x.gguf -f a.wav
  500     1 /Applications/backtext.app/Contents/MacOS/backtext-desktop
";
        let pids =
            |parents: &[u32]| crispasr_server_pids(ps, Path::new("/Users/a/models"), parents);
        assert_eq!(pids(&[1]), vec![9646]);
        assert_eq!(pids(&[500]), vec![10800]);
    }

    #[test]
    fn only_imports_get_more_time_for_long_audio() {
        let secs = |backend, ms, scale| crispasr_timeout(backend, ms, scale).as_secs();
        for ms in [3_000, 60_000] {
            assert_eq!(secs("nemotron", ms, false), 30);
            assert_eq!(secs("cohere", ms, false), 60);
        }
        assert_eq!(secs("nemotron", 60_000, true), 150);
        assert_eq!(secs("cohere", 60_000, true), 300);
        assert!(secs("nemotron", 0, true) >= 30);
    }

    #[test]
    fn whisper_hallucination_filter_drops_subtitles_and_keeps_real_speech() {
        assert!(is_whisper_hallucination("[BLANK_AUDIO]"));
        assert!(is_whisper_hallucination("(Musik)"));
        assert!(is_whisper_hallucination("Vielen Dank fürs Zuschauen!"));
        assert!(is_whisper_hallucination(
            "Untertitel der Amara.org-Community"
        ));
        assert!(is_whisper_hallucination("ja ja ja ja ja"));
        assert!(is_whisper_hallucination("..."));

        assert!(!is_whisper_hallucination(
            "Vielen Dank für das Update, lass uns starten."
        ));
        assert!(!is_whisper_hallucination("Tschüss, bis morgen!"));
        assert!(!is_whisper_hallucination(
            "Wir liefern Version 0.8 am Freitag aus."
        ));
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
        assert_eq!(
            out[0].text,
            "Bevor wir hier anfangen zu filmen, wird geschminkt."
        );

        let mut out2 = Vec::new();
        push_or_stitch_whisper_segment(
            &mut out2,
            ", kannst du auch glaube ich laden .",
            0,
            2000,
            0.94,
        );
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
        assert_eq!(
            split[1].text,
            "Einen wunderschönen guten Tag, lieber Thomas."
        );
        assert_eq!(
            split[2].text,
            "Wir sprechen heute z.B. über 3.5 Prozent Zinsen."
        );
        assert_eq!(split[0].start_ms, 0);
        assert!(split[0].end_ms <= split[1].start_ms);
        assert!(split[1].end_ms <= split[2].start_ms);
        assert_eq!(split[2].end_ms, 11_000);
    }

    #[test]
    fn nemotron_language_and_hotword_extractors_are_clean() {
        assert_eq!(map_nemotron_language("de"), "de-DE");
        assert_eq!(map_nemotron_language("DE-de"), "de-DE");
        assert_eq!(map_nemotron_language("en"), "en-US");
        assert_eq!(map_nemotron_language("auto"), "auto");

        let hw = extract_nemotron_hotwords(
            "Fachbegriffe & Eigennamen: backtext, WeSpeaker, SQLCipher, Nemotron. Und dann haben wir gestern über das Release gesprochen.",
        );
        assert_eq!(hw, "backtext, WeSpeaker, SQLCipher, Nemotron");
        assert_eq!(extract_nemotron_hotwords("   "), "");
    }

    #[test]
    fn openrouter_nemotron_payload_and_response_parser_handle_verbose_and_minimal_formats() {
        let wav = encode_wav_pcm16_bytes(16_000, &vec![0.1f32; 16_000]);
        assert_eq!(&wav[0..4], b"RIFF");
        assert_eq!(&wav[8..12], b"WAVE");
        assert_eq!(wav.len(), 44 + 16_000 * 2);
        assert_eq!(estimate_wav_duration_ms(&wav), 1_000);

        let verbose = build_openrouter_stt_payload(
            DEFAULT_OPENROUTER_NEMOTRON_MODEL,
            &wav,
            "de",
            "Fachbegriffe: backtext, Nemotron",
            true,
        );
        assert_eq!(verbose["model"], "nvidia/nemotron-3.5-transcribe");
        assert_eq!(verbose["input_audio"]["format"], "wav");
        assert_eq!(verbose["language"], "de");
        assert_eq!(verbose["response_format"], "verbose_json");
        assert_eq!(verbose["prompt"], "Fachbegriffe: backtext, Nemotron");

        let minimal = build_openrouter_stt_payload(
            DEFAULT_OPENROUTER_NEMOTRON_MODEL,
            &wav,
            "auto",
            "ignored",
            false,
        );
        assert!(minimal.get("language").is_none());
        assert!(minimal.get("response_format").is_none());
        assert!(minimal.get("prompt").is_none());

        // Verbose segments response
        let seg_resp = serde_json::json!({
            "duration": 6.4,
            "segments": [
                { "start": 0.2, "end": 3.0, "text": "Hallo zusammen, wir testen Nemotron 3.5." },
                { "start": 3.1, "end": 6.2, "text": "Die Erkennung auf Deutsch ist extrem präzise." }
            ]
        });
        let utts = parse_verbose_json_utterances(&seg_resp, 6_400);
        assert_eq!(utts.len(), 2);
        assert_eq!(utts[0].start_ms, 200);
        assert_eq!(utts[0].text, "Hallo zusammen, wir testen Nemotron 3.5.");
        assert_eq!(utts[1].start_ms, 3_100);

        // Minimal text-only fallback response (splits sentences proportionally across duration)
        let text_resp = serde_json::json!({
            "text": "Erster Satz mit genug Länge. Zweiter Satz direkt danach!"
        });
        let utts_min = parse_verbose_json_utterances(&text_resp, 8_000);
        assert_eq!(utts_min.len(), 2);
        assert_eq!(utts_min[0].text, "Erster Satz mit genug Länge.");
        assert_eq!(utts_min[1].text, "Zweiter Satz direkt danach!");
        assert_eq!(utts_min[1].end_ms, 8_000);
    }

    #[test]
    fn nemotron_catalog_and_readiness_status_cover_cloud_and_post_transcribe() {
        let models = list_nemotron_models();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].id, "cohere-transcribe-2-q8_0");
        assert_eq!(models[0].size_mb, 2355);
        assert!(models[0]
            .download_url
            .contains("cstr/cohere-transcribe-2.0-GGUF"));
        assert_eq!(models[1].id, "cohere-transcribe-2-nano-q8_0");
        assert_eq!(models[1].size_mb, 504);
        assert!(models[1]
            .download_url
            .contains("cstr/cohere-transcribe-2.0-nano-GGUF"));

        let vault = SecretVault::open_ephemeral();
        vault.set_secret(KEY_OPENROUTER, "sk-or-test-key").unwrap();

        let mut cfg = AiProviderSettings {
            stt_provider: "openrouter_nemotron".into(),
            ..Default::default()
        };
        let (ready, label) = stt_readiness_status(&cfg, &vault);
        assert!(ready);
        assert!(label.contains("Nemotron 3.5 Transcribe"));

        // Post-meeting LLM transcript polish badge works independently of OpenRouter
        let dg_only_vault = SecretVault::open_ephemeral();
        dg_only_vault
            .set_secret(KEY_DEEPGRAM, "dg-test-key")
            .unwrap();
        cfg.stt_provider = "deepgram".into();
        cfg.llm_transcript_polish = true;
        let (ready2, label2) = stt_readiness_status(&cfg, &dg_only_vault);
        assert!(ready2);
        assert!(
            label2.contains("KI-Transkript-Korrektur"),
            "label was: {label2}"
        );

        // Empty vault + local Cohere Transcribe 2 surfaces specific model hint
        let empty_vault = SecretVault::open_ephemeral();
        let local_cfg = AiProviderSettings {
            stt_provider: "local_nemotron".into(),
            nemotron_model_id: "cohere-transcribe-2-q8_0".into(),
            ..Default::default()
        };
        let (ready3, label3) = stt_readiness_status(&local_cfg, &empty_vault);
        if !ready3 {
            assert!(
                label3.contains("Cohere Transcribe 2"),
                "expected Cohere Transcribe 2 hint, got: {label3}"
            );
        }
    }

    #[test]
    fn delete_local_nemotron_model_removes_installed_gguf_and_rejects_invalid_ids() {
        let dir = std::env::temp_dir().join(format!(
            "backtext-del-model-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let gguf = dir.join("cohere-transcribe-2-nano-q8_0.gguf");
        std::fs::write(&gguf, vec![0u8; 1_200_000]).unwrap();
        assert!(gguf.exists());

        delete_nemotron_model_in_dir(&dir, "cohere-transcribe-2-nano-q8_0").unwrap();
        assert!(!gguf.exists());
        assert!(delete_nemotron_model_in_dir(&dir, "cohere-transcribe-2-nano-q8_0").is_err());
        assert!(delete_nemotron_model_in_dir(&dir, "../escape").is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crispasr_backend_language_and_cohere_silence_guard_work() {
        // Spec lookup maps both built-in Cohere Transcribe 2 models to cohere_v2 & falls back cleanly
        assert_eq!(CRISPASR_MODEL_SPECS.len(), 2);
        assert_eq!(
            find_crispasr_model_spec("cohere-transcribe-2-q8_0").backend,
            "cohere_v2"
        );
        assert!(find_crispasr_model_spec("cohere-transcribe-2-q8_0").disable_lid);
        assert!(!find_crispasr_model_spec("cohere-transcribe-2-q8_0").supports_hotwords);
        assert!(find_crispasr_model_spec("cohere-transcribe-2-q8_0")
            .sha256
            .is_some());
        assert_eq!(
            find_crispasr_model_spec("cohere-transcribe-2-nano-q8_0").backend,
            "cohere_v2"
        );
        assert!(find_crispasr_model_spec("cohere-transcribe-2-nano-q8_0").disable_lid);
        assert!(!find_crispasr_model_spec("cohere-transcribe-2-nano-q8_0").supports_hotwords);
        assert!(find_crispasr_model_spec("cohere-transcribe-2-nano-q8_0")
            .sha256
            .is_some());
        assert_eq!(
            find_crispasr_model_spec("unknown-model-id").id,
            "cohere-transcribe-2-q8_0"
        );

        // Backend language mapping keeps Cohere v1 100% offline inside its 14-language whitelist
        // and uses native auto-detection for Cohere v2 when auto or unsupported
        assert_eq!(
            resolve_crispasr_backend_language("nemotron", "de", "de"),
            "de-DE"
        );
        assert_eq!(
            resolve_crispasr_backend_language("nemotron", "auto", "de"),
            "auto"
        );
        assert_eq!(
            resolve_crispasr_backend_language("parakeet", "auto", "de"),
            "auto"
        );
        assert_eq!(
            resolve_crispasr_backend_language("parakeet", "de", "de"),
            "de"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere", "de", "en"),
            "de"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere", "auto", "de"),
            "de"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere", "auto", "en"),
            "en"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere", "auto", "sv"),
            "en"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere_v2", "de", "en"),
            "de"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere_v2", "auto", "de"),
            "auto"
        );
        assert_eq!(
            resolve_crispasr_backend_language("cohere_v2", "sv", "de"),
            "auto"
        );

        // Cohere silence gate catches digital silence and lets real speech pass
        let silent_wav = encode_wav_pcm16_bytes(16_000, &vec![0.0f32; 8_000]);
        let speech_wav = encode_wav_pcm16_bytes(16_000, &vec![0.08f32; 8_000]);
        assert!(wav_pcm16_is_near_silent(&silent_wav));
        assert!(!wav_pcm16_is_near_silent(&speech_wav));
    }

    #[test]
    fn bpe_word_timestamps_never_split_german_compounds_decimals_or_apostrophes() {
        // Exact whisper-server BPE token sequence from real macOS Voice Typing & Meeting recordings
        let resp = serde_json::json!({
            "segments": [
                {
                    "start": 0.0,
                    "end": 9.2,
                    "text": " Das ist ein Test für die Diktierfunktion. Hier wird Nvidia's Nemotron 3.5 Transcribe verwendet. Es läuft lokal auf meinem MacBook und soweit sieht das eigentlich ganz gut aus.",
                    "words": [
                        {"word": " Das", "start": 0.0, "end": 0.2},
                        {"word": " ist", "start": 0.2, "end": 0.4},
                        {"word": " ein", "start": 0.4, "end": 0.6},
                        {"word": " Test", "start": 0.6, "end": 0.9},
                        {"word": " für", "start": 0.9, "end": 1.1},
                        {"word": " die", "start": 1.1, "end": 1.3},
                        {"word": " D", "start": 1.3, "end": 1.5},
                        {"word": "ikt", "start": 1.5, "end": 1.7},
                        {"word": "ier", "start": 1.7, "end": 1.9},
                        {"word": "fun", "start": 1.9, "end": 2.1},
                        {"word": "ktion", "start": 2.1, "end": 2.4},
                        {"word": ".", "start": 2.4, "end": 2.5},
                        {"word": " Hier", "start": 2.8, "end": 3.1},
                        {"word": " wird", "start": 3.1, "end": 3.4},
                        {"word": " Nvidia", "start": 3.4, "end": 3.9},
                        {"word": "'s", "start": 3.9, "end": 4.0},
                        {"word": " Nem", "start": 4.0, "end": 4.2},
                        {"word": "o", "start": 4.2, "end": 4.3},
                        {"word": "tron", "start": 4.3, "end": 4.6},
                        {"word": " 3.", "start": 4.6, "end": 4.9},
                        {"word": "5", "start": 4.9, "end": 5.1},
                        {"word": " Trans", "start": 5.1, "end": 5.4},
                        {"word": "cribe", "start": 5.4, "end": 5.7},
                        {"word": " ver", "start": 5.7, "end": 5.9},
                        {"word": "wend", "start": 5.9, "end": 6.2},
                        {"word": "et", "start": 6.2, "end": 6.4},
                        {"word": ".", "start": 6.4, "end": 6.5},
                        {"word": " Es", "start": 6.8, "end": 7.0},
                        {"word": " läuft", "start": 7.0, "end": 7.3},
                        {"word": " lo", "start": 7.3, "end": 7.5},
                        {"word": "kal", "start": 7.5, "end": 7.7},
                        {"word": " auf", "start": 7.7, "end": 7.9},
                        {"word": " meinem", "start": 7.9, "end": 8.2},
                        {"word": " MacBook", "start": 8.2, "end": 8.5},
                        {"word": " und", "start": 8.5, "end": 8.6},
                        {"word": " s", "start": 8.6, "end": 8.7},
                        {"word": "owe", "start": 8.7, "end": 8.8},
                        {"word": "it", "start": 8.8, "end": 9.0},
                        {"word": ".", "start": 9.0, "end": 9.2}
                    ]
                },
                {
                    "start": 10.0,
                    "end": 14.0,
                    "text": " Ja, ihr seid schon fleißig zugange, sehe ich hier gerade in den Mails.",
                    "words": [
                        {"word": " Ja", "start": 10.0, "end": 10.2},
                        {"word": ",", "start": 10.2, "end": 10.3},
                        {"word": " ihr", "start": 10.3, "end": 10.5},
                        {"word": " seid", "start": 10.5, "end": 10.7},
                        {"word": " schon", "start": 10.7, "end": 10.9},
                        {"word": " fle", "start": 10.9, "end": 11.1},
                        {"word": "iß", "start": 11.7, "end": 11.9},
                        {"word": "ig", "start": 11.9, "end": 12.1},
                        {"word": " zug", "start": 12.1, "end": 12.3},
                        {"word": "ange", "start": 12.3, "end": 12.6},
                        {"word": ",", "start": 12.6, "end": 12.7},
                        {"word": " sehe", "start": 12.7, "end": 12.9},
                        {"word": " ich", "start": 12.9, "end": 13.0},
                        {"word": " hier", "start": 13.0, "end": 13.2},
                        {"word": " gerade", "start": 13.2, "end": 13.4},
                        {"word": " in", "start": 13.4, "end": 13.5},
                        {"word": " den", "start": 13.5, "end": 13.6},
                        {"word": " M", "start": 13.6, "end": 13.8},
                        {"word": "ails", "start": 13.8, "end": 13.9},
                        {"word": ".", "start": 13.9, "end": 14.0}
                    ]
                }
            ]
        });

        let utts = parse_verbose_json_utterances(&resp, 14_000);
        assert_eq!(utts.len(), 4, "Expected 4 clean sentences: {utts:?}");
        assert_eq!(utts[0].text, "Das ist ein Test für die Diktierfunktion.");
        assert_eq!(
            utts[1].text,
            "Hier wird Nvidia's Nemotron 3.5 Transcribe verwendet."
        );
        assert_eq!(
            utts[2].text,
            "Es läuft lokal auf meinem MacBook und soweit."
        );
        // Even with a 600ms timestamp gap inside "fle" + "iß" + "ig", never split mid-word!
        assert_eq!(
            utts[3].text,
            "Ja, ihr seid schon fleißig zugange, sehe ich hier gerade in den Mails."
        );
    }

    #[test]
    fn whole_word_arrays_and_stripped_subword_safety_guard_work_cleanly() {
        // 1. CrispASR / OpenAI whole-word format (no leading spaces) with an inter-word pause >= 480ms
        let whole_word = serde_json::json!({
            "segments": [{
                "start": 0.0,
                "end": 5.0,
                "text": "Hallo zusammen wie geht es euch heute",
                "words": [
                    {"word": "Hallo", "start": 0.0, "end": 0.4},
                    {"word": "zusammen", "start": 0.45, "end": 1.0},
                    {"word": "wie", "start": 1.8, "end": 2.0},
                    {"word": "geht", "start": 2.05, "end": 2.3},
                    {"word": "es", "start": 2.35, "end": 2.5},
                    {"word": "euch", "start": 2.55, "end": 2.8},
                    {"word": "heute", "start": 2.85, "end": 3.2}
                ]
            }]
        });
        let utts = parse_verbose_json_utterances(&whole_word, 5_000);
        assert_eq!(utts.len(), 2);
        assert_eq!(utts[0].text, "Hallo zusammen");
        assert_eq!(utts[1].text, "wie geht es euch heute");

        // 2. Safety guard: stripped subwords without leading whitespace fall back cleanly to seg["text"]
        let stripped_subwords = serde_json::json!({
            "segments": [{
                "start": 0.0,
                "end": 3.0,
                "text": "Die Diktierfunktion funktioniert lokal.",
                "words": [
                    {"word": "Die", "start": 0.0, "end": 0.2},
                    {"word": "D", "start": 0.2, "end": 0.3},
                    {"word": "ikt", "start": 0.3, "end": 0.5},
                    {"word": "ier", "start": 0.5, "end": 0.7},
                    {"word": "fun", "start": 0.7, "end": 0.9},
                    {"word": "ktion", "start": 0.9, "end": 1.2},
                    {"word": "fun", "start": 1.3, "end": 1.5},
                    {"word": "ktioniert", "start": 1.5, "end": 2.0},
                    {"word": "lo", "start": 2.1, "end": 2.4},
                    {"word": "kal.", "start": 2.4, "end": 2.9}
                ]
            }]
        });
        let utts_safe = parse_verbose_json_utterances(&stripped_subwords, 3_000);
        assert_eq!(utts_safe.len(), 1);
        assert_eq!(utts_safe[0].text, "Die Diktierfunktion funktioniert lokal.");
    }

    #[test]
    fn validates_gguf_and_ggml_model_headers_and_sha256() {
        let dir = std::env::temp_dir().join(format!(
            "backtext_model_hdr_{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).unwrap();

        let gguf_path = dir.join("ok.gguf");
        std::fs::write(&gguf_path, b"GGUF\x03\x00\x00\x00testpayload").unwrap();
        let digest = verify_downloaded_model_file(&gguf_path, &[b"GGUF"]).unwrap();
        assert_eq!(digest.len(), 64);

        let ggjt_path = dir.join("whisper.bin");
        std::fs::write(&ggjt_path, b"tjgg\x01\x00\x00\x00weights").unwrap();
        assert!(verify_downloaded_model_file(&ggjt_path, WHISPER_GGML_MAGICS).is_ok());

        let html_path = dir.join("error.bin");
        std::fs::write(&html_path, b"<!DOCTYPE html><html>404</html>").unwrap();
        assert!(verify_downloaded_model_file(&html_path, &[b"GGUF"]).is_err());
        assert!(verify_downloaded_model_file(&html_path, WHISPER_GGML_MAGICS).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stop_crispasr_server_if_idle_is_noop_when_no_server_running() {
        stop_crispasr_server().await;
        assert!(!stop_crispasr_server_if_idle(std::time::Duration::from_secs(0)).await);
    }

    #[test]
    fn deepgram_keyterms_extracted_and_encoded_safely() {
        let terms = extract_deepgram_keyterms(
            "Glossar & Teilnehmer: Backtext, Cohere Transcribe, Luka.",
            50,
        );
        assert_eq!(
            terms,
            vec![
                "Backtext".to_string(),
                "Cohere Transcribe".to_string(),
                "Luka".to_string(),
            ]
        );

        // Filters 1-char, >50-char, duplicates (CI), and rolling tail after ". ",
        // while preserving dotted identifiers ("Node.js") and title abbreviations ("Dr. Müller").
        let long_term = "A".repeat(51);
        let noisy_prompt = format!(
            "Glossar & Teilnehmer: X, Backtext, backtext, Dr. Müller, Node.js, {long_term}, R&D=100%, Müller. Dies ist ein laufender Satz."
        );
        let filtered = extract_deepgram_keyterms(&noisy_prompt, 50);
        assert_eq!(
            filtered,
            vec![
                "Backtext".to_string(),
                "Dr. Müller".to_string(),
                "Node.js".to_string(),
                "R&D=100%".to_string(),
                "Müller".to_string(),
            ]
        );

        // Percent-encoding & cap at 50 terms in build_deepgram_listen_url
        let url = build_deepgram_listen_url(
            "de",
            "Glossar & Teilnehmer: Backtext, Cohere Transcribe, R&D=100%, Müller.",
        );
        assert!(url.starts_with("https://api.deepgram.com/v1/listen?model=nova-3"));
        assert!(url.contains("&language=de"));
        assert!(url.contains("&keyterm=Backtext"));
        assert!(url.contains("&keyterm=Cohere%20Transcribe"));
        assert!(url.contains("&keyterm=R%26D%3D100%25"));
        assert!(url.contains("&keyterm=M%C3%BCller"));

        let auto_url = build_deepgram_listen_url("auto", "");
        assert!(auto_url.contains("&detect_language=true"));
        assert!(!auto_url.contains("&keyterm="));

        // 60 distinct terms must be capped at 50 keyterm query params
        let sixty_terms = (1..=60)
            .map(|i| format!("Term{i:02}"))
            .collect::<Vec<_>>()
            .join(", ");
        let capped_url =
            build_deepgram_listen_url("en", &format!("Glossar & Teilnehmer: {sixty_terms}."));
        assert_eq!(capped_url.matches("&keyterm=").count(), 50);
    }
}
