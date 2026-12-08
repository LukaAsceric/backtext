use crate::stt::{
    detect_crispasr_binary_path, nemotron_models_directory, verify_downloaded_model_file,
    CrispasrModelSpec, CRISPASR_MODEL_SPECS,
};
use anyhow::{bail, Context, Result};
use backtext_core::{BacktextEvent, EventBus, WhisperModelInfo};
use chrono::Utc;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use tokio::io::AsyncWriteExt;

pub const DEFAULT_REMOTE_STT_CATALOG_URL: &str =
    "https://raw.githubusercontent.com/LukaAsceric/backtext/main/stt-models.json";

const REMOTE_CACHE_FILE: &str = "remote_catalog_cache.json";
const CUSTOM_MODELS_FILE: &str = "custom_models.json";

const MAX_CATALOG_BYTES: usize = 512 * 1024;
const MAX_CATALOG_MODELS: usize = 64;
const MAX_GGUF_HEADER_SCAN_BYTES: u64 = 8 * 1024 * 1024;
const MAX_GGUF_KV_ENTRIES: u64 = 4096;
const MAX_GGUF_STRING_LEN: u64 = 65_536;
const MIN_CUSTOM_GGUF_BYTES: u64 = 1_000_000;
const MAX_CUSTOM_GGUF_BYTES: u64 = 4 * 1024 * 1024 * 1024;

const TRUSTED_GGUF_HOSTS: &[&str] = &[
    "huggingface.co",
    "hf.co",
    "cdn-lfs.huggingface.co",
    "cdn-lfs-us-1.huggingface.co",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "raw.githubusercontent.com",
];

const TRUSTED_CATALOG_HOSTS: &[&str] = &[
    "raw.githubusercontent.com",
    "github.com",
    "objects.githubusercontent.com",
];

fn default_true() -> bool {
    true
}

fn default_source_remote() -> String {
    "remote".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DynamicCrispasrModelSpec {
    pub id: String,
    pub name: String,
    pub short_label: String,
    pub backend: String,
    pub size_mb: u32,
    pub language_support: String,
    pub download_url: String,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub supports_hotwords: bool,
    #[serde(default = "default_true")]
    pub disable_lid: bool,
    #[serde(default = "default_source_remote")]
    pub source: String,
}

impl From<&CrispasrModelSpec> for DynamicCrispasrModelSpec {
    fn from(spec: &CrispasrModelSpec) -> Self {
        Self {
            id: spec.id.to_string(),
            name: spec.name.to_string(),
            short_label: spec.short_label.to_string(),
            backend: spec.backend.to_string(),
            size_mb: spec.size_mb,
            language_support: spec.language_support.to_string(),
            download_url: spec.download_url.to_string(),
            sha256: spec.sha256.map(str::to_string),
            supports_hotwords: spec.supports_hotwords,
            disable_lid: spec.disable_lid,
            source: "builtin".to_string(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct RemoteCatalogFile {
    schema_version: u32,
    models: Vec<DynamicCrispasrModelSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedRemoteCatalog {
    fetched_at_unix: i64,
    models: Vec<DynamicCrispasrModelSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufInspection {
    pub version: u32,
    pub architecture: Option<String>,
    pub name: Option<String>,
    pub detected_backend: Option<String>,
}

pub fn validate_model_id(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.len() > 80 {
        bail!("Ungültige Modell-ID: darf nicht leer oder länger als 80 Zeichen sein");
    }
    if trimmed.contains("..") {
        bail!("Ungültige Modell-ID: '..' ist nicht erlaubt");
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        bail!("Ungültige Modell-ID");
    };
    if !first.is_ascii_alphanumeric() {
        bail!("Ungültige Modell-ID: muss mit Buchstabe oder Ziffer beginnen");
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        bail!("Ungültige Modell-ID: nur ASCII-Buchstaben, Ziffern, '.', '_' und '-' erlaubt");
    }
    Ok(trimmed.to_string())
}

pub fn validate_backend_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim().to_ascii_lowercase();
    if trimmed.is_empty() || trimmed.len() > 48 {
        bail!("Ungültiger Backend-Name");
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        bail!("Ungültiger Backend-Name");
    };
    if !first.is_ascii_alphanumeric() {
        bail!("Ungültiger Backend-Name");
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-')) {
        bail!("Ungültiger Backend-Name: nur a-z, 0-9, '_' und '-' erlaubt");
    }
    Ok(trimmed)
}

pub fn validate_optional_sha256(raw: Option<&str>) -> Result<Option<String>> {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if s.len() != 64 || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("Ungültiger SHA-256-Hash im Modellkatalog");
    }
    Ok(Some(s.to_ascii_lowercase()))
}

fn validate_https_host(url: &reqwest::Url, allowed_hosts: &[&str]) -> Result<String> {
    if url.scheme() != "https" {
        bail!("Es werden nur HTTPS-URLs unterstützt");
    }
    if !url.username().is_empty() || url.password().is_some() {
        bail!("URLs mit Zugangsdaten sind nicht erlaubt");
    }
    if url.port().is_some() {
        bail!("Explizite Ports in Download-URLs sind nicht erlaubt");
    }
    let Some(host) = url.host_str() else {
        bail!("URL enthält keinen Hostnamen");
    };
    let host_low = host.trim_end_matches('.').to_ascii_lowercase();
    if host_low.parse::<IpAddr>().is_ok() {
        bail!("Direkte IP-Adressen sind nicht erlaubt");
    }
    if !allowed_hosts.iter().any(|h| *h == host_low) {
        bail!("Host '{host_low}' ist nicht in der vertrauenswürdigen Allowlist (erlaubt: Hugging Face / GitHub)");
    }
    Ok(host_low)
}

pub fn normalize_and_validate_gguf_download_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let mut url = reqwest::Url::parse(trimmed)
        .with_context(|| format!("Ungültige Download-URL: {trimmed}"))?;
    let host_low = validate_https_host(&url, TRUSTED_GGUF_HOSTS)?;

    if (host_low == "huggingface.co" || host_low == "hf.co") && url.path().contains("/blob/") {
        let rewritten = url.path().replacen("/blob/", "/resolve/", 1);
        url.set_path(&rewritten);
    }

    if !url.path().to_ascii_lowercase().ends_with(".gguf") {
        bail!("Download-URL muss auf eine '.gguf'-Datei zeigen");
    }
    Ok(url.to_string())
}

pub fn validate_catalog_url(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let url = reqwest::Url::parse(trimmed)
        .with_context(|| format!("Ungültige Katalog-URL: {trimmed}"))?;
    let _ = validate_https_host(&url, TRUSTED_CATALOG_HOSTS)?;
    Ok(url.to_string())
}

pub fn sanitize_custom_model_id(raw: &str) -> String {
    let mut slug = String::new();
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if ch == '_' {
            if !slug.is_empty() {
                slug.push('_');
                prev_dash = false;
            }
        } else if !prev_dash && !slug.is_empty() {
            slug.push('-');
            prev_dash = true;
        }
        if slug.len() >= 56 {
            break;
        }
    }
    let trimmed_slug = slug.trim_matches(['-', '_']);
    if trimmed_slug.is_empty() {
        format!("custom-{}", &uuid::Uuid::new_v4().simple().to_string()[..8])
    } else {
        format!("custom-{trimmed_slug}")
    }
}

fn read_u32_le<R: Read>(r: &mut R) -> Result<u32> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}

fn read_u64_le<R: Read>(r: &mut R) -> Result<u64> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b)?;
    Ok(u64::from_le_bytes(b))
}

fn skip_bytes<R: Seek>(r: &mut R, n: u64) -> Result<()> {
    let signed = i64::try_from(n).context("GGUF length overflows i64 seek")?;
    r.seek(SeekFrom::Current(signed))?;
    Ok(())
}

fn read_gguf_string<R: Read>(r: &mut R, max_len: u64) -> Result<String> {
    let len = read_u64_le(r)?;
    if len > max_len {
        bail!("GGUF string exceeds maximum length ({len} bytes)");
    }
    let mut buf = vec![0u8; len as usize];
    r.read_exact(&mut buf)?;
    String::from_utf8(buf).context("GGUF string is not valid UTF-8")
}

fn skip_gguf_string<R: Read + Seek>(r: &mut R) -> Result<()> {
    let len = read_u64_le(r)?;
    if len > MAX_GGUF_STRING_LEN {
        bail!("GGUF string exceeds maximum length ({len} bytes)");
    }
    skip_bytes(r, len)
}

fn scalar_size_for_gguf_type(ty: u32) -> Option<u64> {
    match ty {
        0 | 1 | 7 => Some(1), // UINT8, INT8, BOOL
        2 | 3 => Some(2),     // UINT16, INT16
        4..=6 => Some(4),     // UINT32, INT32, FLOAT32
        10..=12 => Some(8),   // UINT64, INT64, FLOAT64
        _ => None,
    }
}

fn skip_gguf_value<R: Read + Seek>(r: &mut R, value_type: u32, depth: u8) -> Result<()> {
    if depth > 4 {
        bail!("GGUF metadata nesting exceeds maximum depth");
    }
    if let Some(sz) = scalar_size_for_gguf_type(value_type) {
        return skip_bytes(r, sz);
    }
    match value_type {
        8 => skip_gguf_string(r),
        9 => {
            let elem_type = read_u32_le(r)?;
            let count = read_u64_le(r)?;
            if let Some(elem_sz) = scalar_size_for_gguf_type(elem_type) {
                let total = elem_sz
                    .checked_mul(count)
                    .context("GGUF array size overflow")?;
                return skip_bytes(r, total);
            }
            if count > 1_000_000 {
                bail!("GGUF non-scalar array count exceeds limit ({count})");
            }
            for _ in 0..count {
                if r.stream_position()? >= MAX_GGUF_HEADER_SCAN_BYTES {
                    bail!("GGUF metadata exceeds header scan cap");
                }
                skip_gguf_value(r, elem_type, depth + 1)?;
            }
            Ok(())
        }
        other => bail!("Unbekannter GGUF-Metadatentyp {other}"),
    }
}

/// Parses binary GGUF v2/v3 metadata headers to extract `general.architecture` and `general.name`
/// and maps known speech architectures onto CrispASR's runtime backends.
pub fn inspect_gguf_metadata(path: &Path) -> Result<GgufInspection> {
    let file = std::fs::File::open(path).with_context(|| {
        format!(
            "GGUF-Datei konnte nicht geöffnet werden: {}",
            path.display()
        )
    })?;
    let mut r = BufReader::new(file);

    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)
        .context("Datei ist zu kurz für einen gültigen GGUF-Header")?;
    if &magic != b"GGUF" {
        bail!("Ungültige Datei-Signatur: erwartet GGUF-Magic ('GGUF')");
    }

    let version = read_u32_le(&mut r)?;
    if version != 2 && version != 3 {
        bail!("Nicht unterstützte GGUF-Version {version} (erwartet Version 2 oder 3)");
    }

    let _tensor_count = read_u64_le(&mut r)?;
    let kv_count = read_u64_le(&mut r)?;

    let mut architecture: Option<String> = None;
    let mut name: Option<String> = None;

    for _ in 0..kv_count.min(MAX_GGUF_KV_ENTRIES) {
        if r.stream_position()? >= MAX_GGUF_HEADER_SCAN_BYTES {
            break;
        }
        let key = read_gguf_string(&mut r, 1024)?;
        let value_type = read_u32_le(&mut r)?;

        if value_type == 8 && (key == "general.architecture" || key == "general.name") {
            let val = read_gguf_string(&mut r, MAX_GGUF_STRING_LEN)?;
            let clean = val.trim().to_string();
            if key == "general.architecture" && !clean.is_empty() {
                architecture = Some(clean);
            } else if key == "general.name" && !clean.is_empty() {
                name = Some(clean);
            }
            if architecture.is_some() && name.is_some() {
                break;
            }
        } else {
            skip_gguf_value(&mut r, value_type, 0)?;
        }
    }

    let detected_backend = architecture
        .as_deref()
        .and_then(map_gguf_arch_to_crispasr_backend)
        .map(str::to_string);

    Ok(GgufInspection {
        version,
        architecture,
        name,
        detected_backend,
    })
}

/// Mirrors `src/core/arch_backend_map.h` from CrispASR v0.8.57 for ASR architectures.
pub fn map_gguf_arch_to_crispasr_backend(arch: &str) -> Option<&'static str> {
    match arch.trim().to_ascii_lowercase().as_str() {
        "whisper" => Some("whisper"),
        "sidon" => Some("sidon"),
        "nemotron" | "nemotron-asr" | "nemotron-streaming" => Some("nemotron"),
        "gigaam" => Some("gigaam"),
        "dolphin" => Some("dolphin"),
        "parakeet" | "parakeet-tdt" | "parakeet-ja" | "parakeet_ja" | "haas" | "haas-asr"
        | "haas_asr" | "haas-ja" | "haas_ja" => Some("parakeet"),
        "canary" => Some("canary"),
        "canary-qwen" | "canary_qwen" => Some("canary-qwen"),
        "index_echo" => Some("index-echo"),
        "canary-ctc" | "fastconformer-ctc" | "stt-fastconformer-ctc" | "stt_fastconformer_ctc" => {
            Some("fastconformer-ctc")
        }
        "lfm2-audio" => Some("lfm2-audio"),
        "mini-omni2" => Some("mini-omni2"),
        "cohere" | "cohere-transcribe" => Some("cohere"),
        "cohere-transcribe-v2" => Some("cohere_v2"),
        "qwen3-asr" | "qwen3_asr" | "qwen3asr" => Some("qwen3"),
        "voxtral" => Some("voxtral"),
        "voxtral4b" | "voxtral-4b" | "voxtral_4b" => Some("voxtral4b"),
        "higgs-stt" | "higgs_stt" | "higgs-audio-v3-stt" => Some("higgs-stt"),
        "granite-speech" | "granite_speech" | "granitespeech" => Some("granite"),
        "granite-nle" | "granite_nle" | "granitenle" => Some("granite-4.1-nar"),
        "wav2vec2" | "wav2vec2-ctc" | "hubert" | "hubert-ctc" | "data2vec" | "data2vec-audio"
        | "data2vec_audio" => Some("wav2vec2"),
        "glm-asr" | "glm_asr" | "glmasr" => Some("glm-asr"),
        "kyutai-stt" | "kyutai_stt" | "kyutaistt" => Some("kyutai-stt"),
        "firered-asr" | "firered_asr" | "firered" | "firereadasr" | "firered-lid"
        | "firered_lid" => Some("firered-asr"),
        "moonshine" | "moonshine-tiny" | "moonshine-base" => Some("moonshine"),
        "moonshine_streaming" => Some("moonshine-streaming"),
        "gemma4e2b" | "gemma4_e2b" => Some("gemma4-e2b"),
        "omniasr" | "omniasr-ctc" | "omniasr_ctc" | "omniasr-300m" | "omniasr-llm"
        | "omniasr_llm" => Some("omniasr"),
        "mimo-asr" | "mimo_asr" => Some("mimo-asr"),
        "ark-asr" | "ark_asr" | "arkasr" => Some("ark-asr"),
        "moss-audio" | "moss_audio" => Some("moss-audio"),
        "hojo-asr" | "hojo_asr" => Some("hojo-asr"),
        "jais-asr" | "jais_asr" => Some("jais-asr"),
        "moss-transcribe" | "moss_transcribe" => Some("moss-transcribe"),
        "moss-diarize" | "moss_diarize" | "moss-transcribe-diarize" | "moss_transcribe_diarize" => {
            Some("moss-diarize")
        }
        "funasr" | "fun_asr" | "fun-asr" => Some("funasr"),
        "paraformer" => Some("paraformer"),
        "sensevoice" | "sense_voice" | "sense-voice" | "sensevoicesmall" => Some("sensevoice"),
        "vibevoice"
        | "vibevoice-asr"
        | "vibevoice_asr"
        | "vibevoice-bitnet"
        | "vibevoice-asr-bitnet"
        | "vibevoice_bitnet" => Some("vibevoice"),
        _ => None,
    }
}

pub fn infer_backend_from_filename(filename: &str) -> Option<&'static str> {
    let low = filename.trim().to_ascii_lowercase();
    if low.contains("cohere-transcribe-2") || low.contains("cohere_v2") || low.contains("cohere-v2")
    {
        return Some("cohere_v2");
    }
    if low.contains("cohere-transcribe") || low.contains("cohere") {
        return Some("cohere");
    }
    if low.contains("parakeet") || low.contains("fluid-speech") || low.contains("fluid_speech") {
        return Some("parakeet");
    }
    if low.contains("nemotron") {
        return Some("nemotron");
    }
    if low.contains("whisper") {
        return Some("whisper");
    }
    if low.contains("qwen3") {
        return Some("qwen3");
    }
    if low.contains("voxtral4b") || low.contains("voxtral-4b") || low.contains("voxtral_4b") {
        return Some("voxtral4b");
    }
    if low.contains("voxtral") {
        return Some("voxtral");
    }
    if low.contains("canary") {
        return Some("canary");
    }
    if low.contains("granite") {
        return Some("granite");
    }
    if low.contains("moonshine") {
        return Some("moonshine");
    }
    None
}

pub fn default_backend_flags(backend: &str) -> (bool, bool) {
    let supports_hotwords = matches!(backend, "parakeet" | "nemotron");
    let disable_lid = !matches!(backend, "nemotron");
    (supports_hotwords, disable_lid)
}

pub fn parse_crispasr_backends_json(raw: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return set;
    };
    if let Some(arr) = val["backends"].as_array() {
        for item in arr {
            if let Some(name) = item["name"].as_str() {
                if let Ok(clean) = validate_backend_name(name) {
                    set.insert(clean);
                }
            }
        }
    }
    set
}

pub fn parse_crispasr_backends_text(raw: &str) -> HashSet<String> {
    let mut set = HashSet::new();
    let mut in_table = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            if in_table {
                break;
            }
            continue;
        }
        if trimmed.starts_with("---") {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if let Some(first_col) = trimmed.split_whitespace().next() {
            if let Ok(clean) = validate_backend_name(first_col) {
                set.insert(clean);
            }
        }
    }
    set
}

fn supported_backends_cache() -> &'static OnceLock<Option<HashSet<String>>> {
    static CACHE: OnceLock<Option<HashSet<String>>> = OnceLock::new();
    &CACHE
}

fn query_crispasr_supported_backends() -> Option<HashSet<String>> {
    let bin = detect_crispasr_binary_path()?;
    if let Ok(out) = std::process::Command::new(&bin)
        .arg("--list-backends-json")
        .output()
    {
        if out.status.success() {
            let parsed = parse_crispasr_backends_json(&String::from_utf8_lossy(&out.stdout));
            if !parsed.is_empty() {
                return Some(parsed);
            }
        }
    }
    if let Ok(out) = std::process::Command::new(&bin)
        .arg("--list-backends")
        .output()
    {
        if out.status.success() {
            let parsed = parse_crispasr_backends_text(&String::from_utf8_lossy(&out.stdout));
            if !parsed.is_empty() {
                return Some(parsed);
            }
        }
    }
    None
}

/// Returns the set of backend names compiled into the bundled/installed `crispasr` binary,
/// or `None` when no `crispasr` binary is present on this host (e.g. non-macOS test runners).
pub fn detect_crispasr_supported_backends() -> Option<&'static HashSet<String>> {
    supported_backends_cache()
        .get_or_init(query_crispasr_supported_backends)
        .as_ref()
}

fn is_tts_only_backend(name: &str) -> bool {
    name.ends_with("-tts")
        || name.ends_with("-tts-rl")
        || name.ends_with("-vae")
        || matches!(
            name,
            "kokoro"
                | "piper"
                | "orpheus"
                | "melotts"
                | "fastpitch"
                | "arktts"
                | "miotts"
                | "meanvc2"
                | "omnivoice"
                | "cosyvoice3-tts"
                | "cosyvoice3-tts-rl"
                | "voxcpm2-tts"
                | "voxcpm2-vae"
                | "fireredpunc"
        )
}

/// Lists sorted ASR backends available for custom GGUF models (live from `crispasr --list-backends-json`
/// when available, or curated defaults otherwise).
pub fn list_crispasr_backends() -> Vec<String> {
    if let Some(set) = detect_crispasr_supported_backends() {
        let mut out: Vec<String> = set
            .iter()
            .filter(|b| !is_tts_only_backend(b))
            .cloned()
            .collect();
        out.sort();
        if !out.is_empty() {
            return out;
        }
    }
    vec![
        "canary".to_string(),
        "cohere".to_string(),
        "cohere_v2".to_string(),
        "granite".to_string(),
        "moonshine".to_string(),
        "nemotron".to_string(),
        "parakeet".to_string(),
        "qwen3".to_string(),
        "voxtral".to_string(),
        "whisper".to_string(),
    ]
}

pub fn parse_and_validate_remote_catalog(raw_json: &str) -> Result<Vec<DynamicCrispasrModelSpec>> {
    if raw_json.len() > MAX_CATALOG_BYTES {
        bail!("Remote-Modellkatalog überschreitet das Limit von 512 KiB");
    }
    let parsed: RemoteCatalogFile = serde_json::from_str(raw_json)
        .context("Remote-Modellkatalog hat ein ungültiges JSON-Format")?;
    if parsed.schema_version != 1 {
        bail!(
            "Nicht unterstützte Katalog-Schema-Version {} (erwartet: 1)",
            parsed.schema_version
        );
    }
    if parsed.models.len() > MAX_CATALOG_MODELS {
        bail!(
            "Remote-Modellkatalog enthält zu viele Einträge ({} > {MAX_CATALOG_MODELS})",
            parsed.models.len()
        );
    }

    let mut out = Vec::with_capacity(parsed.models.len());
    let mut seen_ids = HashSet::new();
    for entry in parsed.models {
        let id = validate_model_id(&entry.id)?;
        if !seen_ids.insert(id.clone()) {
            bail!("Doppelte Modell-ID '{id}' im Remote-Katalog");
        }
        let backend = validate_backend_name(&entry.backend)?;
        let download_url = normalize_and_validate_gguf_download_url(&entry.download_url)?;
        let sha256 = validate_optional_sha256(entry.sha256.as_deref())?;
        let name = entry.name.trim().to_string();
        if name.is_empty() || name.chars().count() > 140 {
            bail!("Ungültiger Modellname für '{id}'");
        }
        let short_label = if entry.short_label.trim().is_empty() {
            name.chars().take(28).collect()
        } else {
            entry.short_label.trim().chars().take(48).collect()
        };
        let language_support = entry.language_support.trim().to_string();
        let size_mb = entry.size_mb.max(1);
        out.push(DynamicCrispasrModelSpec {
            id,
            name,
            short_label,
            backend,
            size_mb,
            language_support,
            download_url,
            sha256,
            supports_hotwords: entry.supports_hotwords,
            disable_lid: entry.disable_lid,
            source: "remote".to_string(),
        });
    }
    Ok(out)
}

fn write_json_atomic_0600<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4().simple()));
    let bytes = serde_json::to_vec_pretty(value)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(&tmp, &bytes)?;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&tmp, &bytes)?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn read_cached_remote_models(dir: &Path) -> Vec<DynamicCrispasrModelSpec> {
    let path = dir.join(REMOTE_CACHE_FILE);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(cached) = serde_json::from_str::<CachedRemoteCatalog>(&raw) else {
        return Vec::new();
    };
    let mut valid = Vec::new();
    for m in cached.models {
        if validate_model_id(&m.id).is_ok()
            && validate_backend_name(&m.backend).is_ok()
            && normalize_and_validate_gguf_download_url(&m.download_url).is_ok()
            && validate_optional_sha256(m.sha256.as_deref()).is_ok()
        {
            valid.push(DynamicCrispasrModelSpec {
                source: "remote".to_string(),
                ..m
            });
        }
    }
    valid
}

fn read_custom_models_in_dir(dir: &Path) -> Vec<DynamicCrispasrModelSpec> {
    let path = dir.join(CUSTOM_MODELS_FILE);
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(models) = serde_json::from_str::<Vec<DynamicCrispasrModelSpec>>(&raw) else {
        return Vec::new();
    };
    let mut valid = Vec::new();
    for m in models {
        if validate_model_id(&m.id).is_ok() && validate_backend_name(&m.backend).is_ok() {
            valid.push(DynamicCrispasrModelSpec {
                source: "custom".to_string(),
                ..m
            });
        }
    }
    valid
}

pub fn merged_crispasr_specs_in_dir(
    dir: &Path,
    builtins: &[CrispasrModelSpec],
) -> Vec<DynamicCrispasrModelSpec> {
    let mut out: Vec<DynamicCrispasrModelSpec> = builtins.iter().map(Into::into).collect();
    let remote = read_cached_remote_models(dir);
    for rm in remote {
        if let Some(existing) = out.iter_mut().find(|b| b.id == rm.id) {
            if existing.sha256.is_none() && rm.sha256.is_some() {
                existing.sha256 = rm.sha256;
            }
        } else {
            out.push(rm);
        }
    }
    for cm in read_custom_models_in_dir(dir) {
        if let Some(existing) = out.iter_mut().find(|m| m.id == cm.id) {
            *existing = cm;
        } else {
            out.push(cm);
        }
    }
    out
}

pub fn merged_crispasr_specs() -> Vec<DynamicCrispasrModelSpec> {
    let dir = nemotron_models_directory();
    merged_crispasr_specs_in_dir(&dir, CRISPASR_MODEL_SPECS)
}

pub fn spec_to_whisper_model_info(dir: &Path, spec: &DynamicCrispasrModelSpec) -> WhisperModelInfo {
    let file_path = dir.join(format!("{}.gguf", spec.id));
    let installed = file_path.exists()
        && std::fs::metadata(&file_path)
            .map(|m| m.len() >= MIN_CUSTOM_GGUF_BYTES)
            .unwrap_or(false);
    let backend_supported = match detect_crispasr_supported_backends() {
        Some(supported) => supported.contains(&spec.backend),
        None => true,
    };
    WhisperModelInfo {
        id: spec.id.clone(),
        name: spec.name.clone(),
        size_mb: spec.size_mb,
        language_support: spec.language_support.clone(),
        download_url: spec.download_url.clone(),
        installed,
        local_path: if installed {
            Some(file_path.display().to_string())
        } else {
            None
        },
        downloading: false,
        progress_pct: if installed { 100 } else { 0 },
        backend: Some(spec.backend.clone()),
        source: Some(spec.source.clone()),
        backend_supported,
    }
}

pub async fn refresh_remote_stt_catalog(http: &reqwest::Client) -> Result<Vec<WhisperModelInfo>> {
    let catalog_url = match std::env::var("BACKTEXT_STT_CATALOG_URL") {
        Ok(raw) if !raw.trim().is_empty() => validate_catalog_url(&raw)?,
        _ => DEFAULT_REMOTE_STT_CATALOG_URL.to_string(),
    };

    let resp = http
        .get(&catalog_url)
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?;

    if let Some(len) = resp.content_length() {
        if len > MAX_CATALOG_BYTES as u64 {
            bail!("Remote-Modellkatalog ist zu groß ({len} Bytes)");
        }
    }

    let bytes = resp.bytes().await?;
    if bytes.len() > MAX_CATALOG_BYTES {
        bail!("Remote-Modellkatalog überschreitet das Limit von 512 KiB");
    }

    let text =
        std::str::from_utf8(&bytes).context("Remote-Modellkatalog ist kein gültiges UTF-8")?;
    let models = parse_and_validate_remote_catalog(text)?;

    let cache = CachedRemoteCatalog {
        fetched_at_unix: Utc::now().timestamp(),
        models,
    };
    let dir = nemotron_models_directory();
    write_json_atomic_0600(&dir.join(REMOTE_CACHE_FILE), &cache)?;
    Ok(crate::stt::list_nemotron_models())
}

fn resolve_local_gguf_path(raw_input: &str) -> Result<PathBuf> {
    let trimmed = raw_input.trim();
    let candidate = if trimmed.starts_with("file://") {
        let url = reqwest::Url::parse(trimmed)
            .with_context(|| format!("Ungültiger file://-Pfad: {trimmed}"))?;
        url.to_file_path()
            .map_err(|_| anyhow::anyhow!("Ungültige lokale Datei-URL: {trimmed}"))?
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var("HOME").context("HOME-Umgebungsvariable fehlt")?;
        PathBuf::from(home).join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    let canonical = std::fs::canonicalize(&candidate)
        .with_context(|| format!("Lokale GGUF-Datei nicht gefunden: {}", candidate.display()))?;
    let meta = std::fs::metadata(&canonical)?;
    if !meta.is_file() {
        bail!("Pfad ist keine reguläre Datei: {}", canonical.display());
    }
    let ext_ok = canonical
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("gguf"))
        .unwrap_or(false);
    if !ext_ok {
        bail!("Datei muss die Endung '.gguf' haben");
    }
    if meta.len() < MIN_CUSTOM_GGUF_BYTES {
        bail!("GGUF-Datei ist unerwartet klein ({} Bytes)", meta.len());
    }
    if meta.len() > MAX_CUSTOM_GGUF_BYTES {
        bail!("GGUF-Datei überschreitet das 4-GiB-Limit");
    }
    Ok(canonical)
}

fn pick_unique_custom_id(existing_ids: &HashSet<String>, base_seed: &str) -> Result<String> {
    let base = sanitize_custom_model_id(base_seed);
    if !existing_ids.contains(&base) {
        return validate_model_id(&base);
    }
    for n in 2..=99u32 {
        let candidate = format!("{base}-{n}");
        if !existing_ids.contains(&candidate) {
            return validate_model_id(&candidate);
        }
    }
    let fallback = format!("custom-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    validate_model_id(&fallback)
}

fn short_label_from_name(name: &str) -> String {
    let clean = name.trim();
    if clean.chars().count() <= 26 {
        clean.to_string()
    } else {
        let mut s: String = clean.chars().take(25).collect();
        s.push('…');
        s
    }
}

pub async fn add_custom_gguf_model_in_dir(
    dir: &Path,
    builtins: &[CrispasrModelSpec],
    http: &reqwest::Client,
    source_input: &str,
    display_name: Option<&str>,
    backend_override: Option<&str>,
    events: &EventBus,
) -> Result<WhisperModelInfo> {
    let trimmed_source = source_input.trim();
    if trimmed_source.is_empty() {
        bail!(
            "Bitte eine lokale '.gguf'-Datei oder eine HTTPS-URL (Hugging Face / GitHub) angeben"
        );
    }

    let explicit_backend = match backend_override.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) if !raw.eq_ignore_ascii_case("auto") => {
            let b = validate_backend_name(raw)?;
            if let Some(supported) = detect_crispasr_supported_backends() {
                if !supported.contains(&b) {
                    bail!(
                        "Die gebündelte CrispASR-Engine unterstützt das Backend '{b}' noch nicht (App-Update nötig)"
                    );
                }
            }
            Some(b)
        }
        _ => None,
    };

    tokio::fs::create_dir_all(dir).await?;

    let is_remote = trimmed_source.starts_with("https://") || trimmed_source.starts_with("http://");

    let (staging_path, filename_hint, canonical_source, is_existing_inside_dir, file_bytes) =
        if is_remote {
            let validated_url = normalize_and_validate_gguf_download_url(trimmed_source)?;
            let url_parsed = reqwest::Url::parse(&validated_url)?;
            let fname = url_parsed
                .path_segments()
                .and_then(|mut segs| segs.next_back())
                .unwrap_or("custom-model.gguf")
                .to_string();

            let tmp = dir.join(format!(
                "custom-import.{}.gguf.part",
                uuid::Uuid::new_v4().simple()
            ));
            let tmp_label = sanitize_custom_model_id(fname.strip_suffix(".gguf").unwrap_or(&fname));

            let dl_res: Result<u64> = async {
                let resp = http
                    .get(&validated_url)
                    .timeout(std::time::Duration::from_secs(1800))
                    .send()
                    .await?
                    .error_for_status()?;

                if resp.url().scheme() != "https" {
                    bail!("Unsicheres HTTPS-Redirect auf Nicht-HTTPS-Ziel abgelehnt");
                }
                let total = resp.content_length().unwrap_or(1_500_000_000);
                let mut stream = resp.bytes_stream();
                let mut file = tokio::fs::File::create(&tmp).await?;
                let mut downloaded: u64 = 0;
                let mut last_pct: u8 = 0;

                while let Some(chunk_res) = stream.next().await {
                    let chunk = chunk_res?;
                    downloaded = downloaded.saturating_add(chunk.len() as u64);
                    if downloaded > MAX_CUSTOM_GGUF_BYTES {
                        bail!("Heruntergeladenes GGUF-Modell überschreitet das 4-GiB-Limit");
                    }
                    file.write_all(&chunk).await?;
                    let pct = ((downloaded.saturating_mul(100)) / total.max(1)).min(95) as u8;
                    if pct >= last_pct + 2 {
                        last_pct = pct;
                        events.publish(BacktextEvent::ModelDownloadProgress {
                            model_id: tmp_label.clone(),
                            progress_pct: pct,
                            installed: false,
                            error: None,
                        });
                    }
                }
                file.flush().await?;
                drop(file);
                if downloaded < MIN_CUSTOM_GGUF_BYTES {
                    bail!("Heruntergeladene GGUF-Datei ist unerwartet klein ({downloaded} Bytes)");
                }
                let _sha = verify_downloaded_model_file(&tmp, &[b"GGUF"])?;
                Ok(downloaded)
            }
            .await;

            match dl_res {
                Ok(len) => (tmp, fname, validated_url, false, len),
                Err(err) => {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    events.publish(BacktextEvent::ModelDownloadProgress {
                        model_id: tmp_label,
                        progress_pct: 0,
                        installed: false,
                        error: Some(err.to_string()),
                    });
                    return Err(err);
                }
            }
        } else {
            let src = resolve_local_gguf_path(trimmed_source)?;
            let meta = std::fs::metadata(&src)?;
            let fname = src
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("custom-model.gguf")
                .to_string();
            let dir_canon = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
            let already_here = src.parent() == Some(dir_canon.as_path());
            if already_here {
                (
                    src.clone(),
                    fname,
                    src.display().to_string(),
                    true,
                    meta.len(),
                )
            } else {
                let tmp = dir.join(format!(
                    "custom-import.{}.gguf.part",
                    uuid::Uuid::new_v4().simple()
                ));
                if let Err(err) = tokio::fs::copy(&src, &tmp).await {
                    let _ = tokio::fs::remove_file(&tmp).await;
                    return Err(err.into());
                }
                (tmp, fname, src.display().to_string(), false, meta.len())
            }
        };

    let inspection = match inspect_gguf_metadata(&staging_path) {
        Ok(insp) => insp,
        Err(err) => {
            if !is_existing_inside_dir {
                let _ = tokio::fs::remove_file(&staging_path).await;
            }
            return Err(err);
        }
    };

    let backend = if let Some(b) = explicit_backend {
        b
    } else if let Some(b) = inspection.detected_backend.clone() {
        b
    } else if let Some(b) = infer_backend_from_filename(&filename_hint) {
        b.to_string()
    } else {
        if !is_existing_inside_dir {
            let _ = tokio::fs::remove_file(&staging_path).await;
        }
        let arch_hint = inspection.architecture.as_deref().unwrap_or("unbekannt");
        bail!(
            "GGUF-Architektur ('{arch_hint}') konnte keinem CrispASR-Backend zugeordnet werden. Bitte das passende Backend manuell auswählen."
        );
    };

    if let Some(supported) = detect_crispasr_supported_backends() {
        if !supported.contains(&backend) {
            if !is_existing_inside_dir {
                let _ = tokio::fs::remove_file(&staging_path).await;
            }
            bail!(
                "Die gebündelte CrispASR-Engine unterstützt das erkannte Backend '{backend}' noch nicht (App-Update nötig)"
            );
        }
    }

    let existing_specs = merged_crispasr_specs_in_dir(dir, builtins);
    let existing_ids: HashSet<String> = existing_specs.iter().map(|m| m.id.clone()).collect();

    let stem_seed = filename_hint
        .strip_suffix(".gguf")
        .or_else(|| filename_hint.strip_suffix(".GGUF"))
        .unwrap_or(&filename_hint);
    let model_id = if is_existing_inside_dir
        && staging_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| validate_model_id(s).is_ok() && s.starts_with("custom-"))
            .unwrap_or(false)
    {
        staging_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap()
            .to_string()
    } else {
        pick_unique_custom_id(
            &existing_ids,
            display_name
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(stem_seed),
        )?
    };

    let dest = dir.join(format!("{model_id}.gguf"));
    if !is_existing_inside_dir || staging_path != dest {
        tokio::fs::rename(&staging_path, &dest).await?;
    }

    let resolved_name = display_name
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .or_else(|| inspection.name.clone())
        .unwrap_or_else(|| stem_seed.to_string());
    let clean_name: String = resolved_name.chars().take(120).collect();
    let (supports_hotwords, disable_lid) = default_backend_flags(&backend);
    let size_mb = (file_bytes / (1024 * 1024)).max(1) as u32;
    let arch_info = inspection
        .architecture
        .as_deref()
        .map(|a| format!(" · Arch: {a}"))
        .unwrap_or_default();

    let new_spec = DynamicCrispasrModelSpec {
        id: model_id.clone(),
        name: clean_name.clone(),
        short_label: short_label_from_name(&clean_name),
        backend: backend.clone(),
        size_mb,
        language_support: format!("Eigenes GGUF ({backend}{arch_info}) · Metal"),
        download_url: canonical_source,
        sha256: None,
        supports_hotwords,
        disable_lid,
        source: "custom".to_string(),
    };

    let mut custom_list = read_custom_models_in_dir(dir);
    if let Some(slot) = custom_list.iter_mut().find(|m| m.id == new_spec.id) {
        *slot = new_spec.clone();
    } else {
        custom_list.push(new_spec.clone());
    }
    write_json_atomic_0600(&dir.join(CUSTOM_MODELS_FILE), &custom_list)?;

    if is_remote {
        events.publish(BacktextEvent::ModelDownloadProgress {
            model_id: model_id.clone(),
            progress_pct: 100,
            installed: true,
            error: None,
        });
    }

    Ok(spec_to_whisper_model_info(dir, &new_spec))
}

pub async fn add_custom_gguf_model(
    http: &reqwest::Client,
    source_input: &str,
    display_name: Option<&str>,
    backend_override: Option<&str>,
    events: &EventBus,
) -> Result<WhisperModelInfo> {
    let dir = nemotron_models_directory();
    add_custom_gguf_model_in_dir(
        &dir,
        CRISPASR_MODEL_SPECS,
        http,
        source_input,
        display_name,
        backend_override,
        events,
    )
    .await
}

pub fn remove_custom_gguf_model_in_dir(dir: &Path, model_id: &str) -> Result<()> {
    let clean_id = validate_model_id(model_id)?;
    let mut custom_list = read_custom_models_in_dir(dir);
    let before = custom_list.len();
    custom_list.retain(|m| m.id != clean_id);
    if custom_list.len() == before {
        bail!("Eigenes GGUF-Modell '{clean_id}' wurde nicht gefunden");
    }
    write_json_atomic_0600(&dir.join(CUSTOM_MODELS_FILE), &custom_list)?;
    let model_file = dir.join(format!("{clean_id}.gguf"));
    if model_file.exists() {
        let _ = std::fs::remove_file(&model_file);
    }
    Ok(())
}

pub fn remove_custom_gguf_model(model_id: &str) -> Result<Vec<WhisperModelInfo>> {
    let dir = nemotron_models_directory();
    remove_custom_gguf_model_in_dir(&dir, model_id)?;
    Ok(crate::stt::list_nemotron_models())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_gguf_str(buf: &mut Vec<u8>, s: &str) {
        buf.extend_from_slice(&(s.len() as u64).to_le_bytes());
        buf.extend_from_slice(s.as_bytes());
    }

    fn build_test_gguf_v3(kvs: &[(&str, &str)], extra_scalar_and_str_array: bool) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"GGUF");
        buf.extend_from_slice(&3u32.to_le_bytes());
        buf.extend_from_slice(&0u64.to_le_bytes()); // tensor_count
        let extra_cnt = if extra_scalar_and_str_array {
            2u64
        } else {
            0u64
        };
        buf.extend_from_slice(&((kvs.len() as u64) + extra_cnt).to_le_bytes());

        if extra_scalar_and_str_array {
            // UINT32 entry that must be skipped before reading string metadata
            push_gguf_str(&mut buf, "general.alignment");
            buf.extend_from_slice(&4u32.to_le_bytes()); // UINT32
            buf.extend_from_slice(&32u32.to_le_bytes());

            // STRING array entry (`type = 9`, `elem = 8`) to verify array skipping
            push_gguf_str(&mut buf, "tokenizer.ggml.tokens");
            buf.extend_from_slice(&9u32.to_le_bytes()); // ARRAY
            buf.extend_from_slice(&8u32.to_le_bytes()); // STRING
            buf.extend_from_slice(&2u64.to_le_bytes()); // len = 2
            push_gguf_str(&mut buf, "hello");
            push_gguf_str(&mut buf, "world");
        }

        for (k, v) in kvs {
            push_gguf_str(&mut buf, k);
            buf.extend_from_slice(&8u32.to_le_bytes()); // STRING
            push_gguf_str(&mut buf, v);
        }
        buf
    }

    #[test]
    fn gguf_binary_parser_extracts_architecture_and_maps_crispasr_backend() {
        let tmp = std::env::temp_dir().join(format!(
            "backtext-gguf-test-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&tmp).unwrap();

        let p_cohere = tmp.join("cohere2.gguf");
        std::fs::write(
            &p_cohere,
            build_test_gguf_v3(
                &[
                    ("general.architecture", "cohere-transcribe-v2"),
                    ("general.name", "Cohere Transcribe 2"),
                ],
                true,
            ),
        )
        .unwrap();
        let insp = inspect_gguf_metadata(&p_cohere).unwrap();
        assert_eq!(insp.version, 3);
        assert_eq!(insp.architecture.as_deref(), Some("cohere-transcribe-v2"));
        assert_eq!(insp.name.as_deref(), Some("Cohere Transcribe 2"));
        assert_eq!(insp.detected_backend.as_deref(), Some("cohere_v2"));

        let p_qwen = tmp.join("qwen3.gguf");
        std::fs::write(
            &p_qwen,
            build_test_gguf_v3(&[("general.architecture", "qwen3_asr")], false),
        )
        .unwrap();
        assert_eq!(
            inspect_gguf_metadata(&p_qwen)
                .unwrap()
                .detected_backend
                .as_deref(),
            Some("qwen3")
        );

        let p_bad = tmp.join("not-gguf.gguf");
        std::fs::write(&p_bad, b"NOPE1234567890").unwrap();
        assert!(inspect_gguf_metadata(&p_bad).is_err());

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn remote_catalog_validates_repo_manifest_and_blocks_unsafe_entries() {
        let raw_manifest = include_str!("../../../stt-models.json");
        let parsed = parse_and_validate_remote_catalog(raw_manifest).unwrap();
        assert_eq!(parsed.len(), 2);
        assert!(parsed.iter().any(|m| m.id == "cohere-transcribe-2-q8_0"));
        assert!(parsed
            .iter()
            .any(|m| m.id == "cohere-transcribe-2-nano-q8_0"));
        let nano = parsed
            .iter()
            .find(|m| m.id == "cohere-transcribe-2-nano-q8_0")
            .unwrap();
        assert_eq!(nano.backend, "cohere_v2");
        assert!(nano.sha256.is_some());

        // Reject path traversal ID
        let bad_id = r#"{"schema_version":1,"models":[{"id":"../evil","name":"Bad","short_label":"Bad","backend":"cohere_v2","size_mb":100,"language_support":"DE","download_url":"https://huggingface.co/a/b/resolve/main/m.gguf"}]}"#;
        assert!(parse_and_validate_remote_catalog(bad_id).is_err());

        // Reject CLI flag injection in backend
        let bad_backend = r#"{"schema_version":1,"models":[{"id":"good-id","name":"Bad","short_label":"Bad","backend":"--exec","size_mb":100,"language_support":"DE","download_url":"https://huggingface.co/a/b/resolve/main/m.gguf"}]}"#;
        assert!(parse_and_validate_remote_catalog(bad_backend).is_err());

        // Reject untrusted HTTP / host URL
        let bad_url = r#"{"schema_version":1,"models":[{"id":"good-id","name":"Bad","short_label":"Bad","backend":"parakeet","size_mb":100,"language_support":"DE","download_url":"https://evil.example.com/m.gguf"}]}"#;
        assert!(parse_and_validate_remote_catalog(bad_url).is_err());
    }

    #[test]
    fn gguf_download_url_rewrites_hf_blob_and_rejects_untrusted_urls() {
        assert_eq!(
            normalize_and_validate_gguf_download_url(
                "https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/blob/main/cohere-transcribe-2-q8_0.gguf"
            )
            .unwrap(),
            "https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/resolve/main/cohere-transcribe-2-q8_0.gguf"
        );
        assert!(normalize_and_validate_gguf_download_url(
            "http://huggingface.co/a/b/resolve/main/m.gguf"
        )
        .is_err());
        assert!(normalize_and_validate_gguf_download_url("https://127.0.0.1/m.gguf").is_err());
        assert!(normalize_and_validate_gguf_download_url(
            "https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/resolve/main/README.md"
        )
        .is_err());
    }

    #[tokio::test]
    async fn custom_gguf_local_import_merge_and_removal_work_cleanly() {
        let base = std::env::temp_dir().join(format!(
            "backtext-catalog-flow-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let models_dir = base.join("models");
        let import_dir = base.join("downloads");
        std::fs::create_dir_all(&models_dir).unwrap();
        std::fs::create_dir_all(&import_dir).unwrap();

        // Built-in catalog starts with the 2 Cohere Transcribe 2 variants
        assert_eq!(CRISPASR_MODEL_SPECS.len(), 2);

        // Populate remote cache with an additional future remote-only entry
        let remote_json = r#"{
            "schema_version": 1,
            "models": [
                {
                    "id": "cohere-transcribe-2-q8_0",
                    "name": "Cohere Transcribe 2 (2B Q8_0 · Höchste Genauigkeit)",
                    "short_label": "Cohere Transcribe 2 (2B)",
                    "backend": "cohere_v2",
                    "size_mb": 2355,
                    "language_support": "14 Sprachen + Auto-LID",
                    "download_url": "https://huggingface.co/cstr/cohere-transcribe-2.0-GGUF/resolve/main/cohere-transcribe-2-q8_0.gguf",
                    "sha256": "4f9e7fa9b5af1f4f993d6984f2218ffa38502a8578dc821f99aecefbea561820",
                    "supports_hotwords": false,
                    "disable_lid": true
                },
                {
                    "id": "remote-preview-asr-q8_0",
                    "name": "Remote Preview ASR Q8_0",
                    "short_label": "Remote Preview",
                    "backend": "cohere_v2",
                    "size_mb": 900,
                    "language_support": "Multilingual",
                    "download_url": "https://huggingface.co/cstr/remote-preview-GGUF/resolve/main/remote-preview-asr-q8_0.gguf",
                    "supports_hotwords": false,
                    "disable_lid": true
                }
            ]
        }"#;
        let remote_models = parse_and_validate_remote_catalog(remote_json).unwrap();
        write_json_atomic_0600(
            &models_dir.join(REMOTE_CACHE_FILE),
            &CachedRemoteCatalog {
                fetched_at_unix: Utc::now().timestamp(),
                models: remote_models,
            },
        )
        .unwrap();
        let merged = merged_crispasr_specs_in_dir(&models_dir, CRISPASR_MODEL_SPECS);
        assert_eq!(merged.len(), 3);
        let remote_only = merged
            .iter()
            .find(|m| m.id == "remote-preview-asr-q8_0")
            .unwrap();
        assert_eq!(remote_only.source, "remote");

        // Prepare a valid 1.1 MB GGUF file with parakeet-tdt architecture
        let src_file = import_dir.join("My Custom Parakeet.gguf");
        let mut bytes = build_test_gguf_v3(
            &[
                ("general.architecture", "parakeet-tdt"),
                ("general.name", "Custom Parakeet TDT"),
            ],
            false,
        );
        bytes.resize(1_100_000, 0);
        std::fs::write(&src_file, bytes).unwrap();

        let http = reqwest::Client::new();
        let events = EventBus::default();
        let added = add_custom_gguf_model_in_dir(
            &models_dir,
            CRISPASR_MODEL_SPECS,
            &http,
            src_file.to_str().unwrap(),
            None,
            None,
            &events,
        )
        .await
        .unwrap();

        assert!(added.id.starts_with("custom-"));
        assert_eq!(added.backend.as_deref(), Some("parakeet"));
        assert_eq!(added.source.as_deref(), Some("custom"));
        assert!(added.installed);
        assert!(models_dir.join(format!("{}.gguf", added.id)).exists());

        let with_custom = merged_crispasr_specs_in_dir(&models_dir, CRISPASR_MODEL_SPECS);
        assert_eq!(with_custom.len(), 4);

        remove_custom_gguf_model_in_dir(&models_dir, &added.id).unwrap();
        assert!(!models_dir.join(format!("{}.gguf", added.id)).exists());
        let after_remove = merged_crispasr_specs_in_dir(&models_dir, CRISPASR_MODEL_SPECS);
        assert_eq!(after_remove.len(), 3);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn parses_crispasr_backend_json_and_text_outputs() {
        let json = r#"{"backends":[{"name":"whisper","caps":["native_ts"]},{"name":"cohere_v2","caps":[]}]}"#;
        let parsed = parse_crispasr_backends_json(json);
        assert!(parsed.contains("whisper"));
        assert!(parsed.contains("cohere_v2"));

        let text = "crispasr backends (2):\n\n  backend   native-ts\n  -------   ---------\n  parakeet     Y\n  cohere_v2    Y\n\nUse --backend NAME";
        let parsed_txt = parse_crispasr_backends_text(text);
        assert!(parsed_txt.contains("parakeet"));
        assert!(parsed_txt.contains("cohere_v2"));
    }
}
