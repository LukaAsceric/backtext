pub mod tasks;
pub use tasks::{
    calibrate_and_validate_proposal, classify_task_source_kind, compute_task_fingerprint,
    extract_offline_high_confidence_tasks, extract_offline_task_completions, has_completion_signal,
    is_evidence_grounded, prequalify_context_for_tasks, strip_email_quotes_and_signatures,
    validate_task_completion_proposal, OpenTaskRef, PrequalifiedTaskContext, RawTaskProposal,
    TaskCompletionProposal, TaskSourceInput,
};

use backtext_core::{
    ClipboardItem, ContextEpisode, ContextSnapshot, ExtractionMethod, PrivacyRule,
    PrivacyShieldSettings, UserProfile, VocabularyEntry,
};
use chrono::Utc;
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawContextCandidate {
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub dwell_ms: u64,
    pub dhash_u64: u64,
    pub visible_text: String,
    pub extraction_method: ExtractionMethod,
    pub is_private_browsing: bool,
    pub is_secure_field_focused: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "decision", rename_all = "snake_case")]
pub enum FilterDecision {
    BlockedByPrivacy {
        reason: String,
    },
    DroppedAsNoise {
        reason: String,
    },
    MergedDuplicate {
        previous_snapshot_id: String,
        added_dwell_ms: u64,
    },
    Accepted {
        snapshot: Box<ContextSnapshot>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScrubberPreview {
    pub blocked: bool,
    pub block_reason: Option<String>,
    pub scrubbed_text: String,
    pub redacted_secrets_count: u32,
    pub relevance_score: f32,
    pub matched_project: Option<String>,
}

/// Computes the bit Hamming distance between two 64-bit perceptual difference hashes (`dHash`).
pub fn dhash_hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Computes an 8x8 luminance difference hash (`dHash`) from raw grayscale pixels (at least 9x8).
pub fn compute_dhash_from_luma_grid(width: usize, height: usize, luma: &[u8]) -> u64 {
    if width < 9 || height < 8 || luma.len() < width * height {
        return 0;
    }
    let mut hash = 0_u64;
    let mut bit = 0;
    for row in 0..8 {
        let y = row * height / 8;
        for col in 0..8 {
            let x_left = col * width / 9;
            let x_right = (col + 1) * width / 9;
            let left = luma[y * width + x_left];
            let right = luma[y * width + x_right];
            if left > right {
                hash |= 1_u64 << bit;
            }
            bit += 1;
        }
    }
    hash
}

fn secret_regexes() -> &'static Vec<Regex> {
    static RE: OnceLock<Vec<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        vec![
            // OpenAI / Anthropic / Stripe / Google / Groq / Slack / GitHub / AWS tokens
            Regex::new(r"\b(?:sk-[A-Za-z0-9_-]{16,}|sk-ant-[A-Za-z0-9_-]{16,}|(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{16,}|gh[pousr]_[A-Za-z0-9]{20,}|xox[baprs]-[A-Za-z0-9-]{16,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{33,}|gsk_[A-Za-z0-9]{20,})\b").unwrap(),
            // Authorization Bearer tokens
            Regex::new(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{16,}").unwrap(),
            // Database connection URLs with embedded passwords
            Regex::new(r#"(?i)\b(?:postgres(?:ql)?|mysql|mariadb|mongodb(?:\+srv)?|redis|rediss|amqp|amqps)://[^/\s:@]+:[^/\s@]+@[^\s"'<>]+"#).unwrap(),
            // JWT tokens
            Regex::new(r"\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b").unwrap(),
            // PEM private key blocks
            Regex::new(r"-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z ]*PRIVATE KEY-----").unwrap(),
            // One-time passcodes / 2FA verification codes (e.g. OTP: 482910, Bestätigungscode: 123456)
            Regex::new(r"(?i)\b(?:otp|2fa|tan|einmalcode|bestätigungscode|verification code|security code)\s*[:=#-]?\s*\d{6,8}\b").unwrap(),
        ]
    })
}

fn luhn_valid(digits: &str) -> bool {
    if digits.len() < 13 || digits.len() > 19 {
        return false;
    }
    let mut sum = 0;
    let mut alt = false;
    for ch in digits.chars().rev() {
        let Some(mut d) = ch.to_digit(10) else {
            return false;
        };
        if alt {
            d *= 2;
            if d > 9 {
                d -= 9;
            }
        }
        sum += d;
        alt = !alt;
    }
    sum % 10 == 0
}

/// Redacts passwords, API keys, OTPs, PEM keys, alphanumeric IBANs, DB credentials,
/// Bearer tokens, and Luhn-verified credit card numbers locally.
pub fn scrub_secrets_and_pii(input: &str) -> (String, u32) {
    let mut redacted = 0_u32;
    let mut text = input.to_string();

    for re in secret_regexes() {
        let count = re.find_iter(&text).count() as u32;
        if count > 0 {
            redacted += count;
            text = re.replace_all(&text, "[REDACTED_SECRET]").into_owned();
        }
    }

    // Explicit password / secret assignments (including prefixed env vars like OPENAI_API_KEY=...)
    // Handled after token redaction and skipping already-redacted values for idempotency.
    static ASSIGN_RE: OnceLock<Regex> = OnceLock::new();
    let assign_re = ASSIGN_RE.get_or_init(|| {
        Regex::new(r#"(?i)\b[A-Za-z0-9_]*(?:passwort|password|passwd|secret_key|secret|api_key|apikey|access_token|auth_token|private_key)\s*[:=]\s*['"]?\S{4,}"#).unwrap()
    });
    text = assign_re
        .replace_all(&text, |caps: &regex::Captures| {
            let raw = &caps[0];
            if raw.contains("[REDACTED_SECRET]") || raw.contains("[REDACTED_CARD]") {
                raw.to_string()
            } else {
                redacted += 1;
                "[REDACTED_SECRET]".to_string()
            }
        })
        .into_owned();

    // International alphanumeric IBAN check (15..=34 chars without spaces, >= 6 digits)
    static IBAN_RE: OnceLock<Regex> = OnceLock::new();
    let iban_re = IBAN_RE.get_or_init(|| {
        Regex::new(r"\b[A-Z]{2}\d{2}[ ]?(?:[A-Z0-9]{4}[ ]?){2,7}[A-Z0-9]{1,4}\b").unwrap()
    });
    text = iban_re
        .replace_all(&text, |caps: &regex::Captures| {
            let raw = &caps[0];
            let compact_len = raw.chars().filter(|c| !c.is_whitespace()).count();
            let digit_count = raw.bytes().filter(|b| b.is_ascii_digit()).count();
            if (15..=34).contains(&compact_len) && digit_count >= 6 {
                redacted += 1;
                "[REDACTED_SECRET]".to_string()
            } else {
                raw.to_string()
            }
        })
        .into_owned();

    // Credit card check with Luhn validation to prevent false positives
    static CC_RE: OnceLock<Regex> = OnceLock::new();
    let cc_re = CC_RE.get_or_init(|| Regex::new(r"\b(?:\d[ -]*?){13,19}\b").unwrap());
    text = cc_re
        .replace_all(&text, |caps: &regex::Captures| {
            let raw = &caps[0];
            let digits: String = raw.chars().filter(|c| c.is_ascii_digit()).collect();
            if luhn_valid(&digits) {
                redacted += 1;
                "[REDACTED_CARD]".to_string()
            } else {
                raw.to_string()
            }
        })
        .into_owned();

    (text, redacted)
}

fn is_sensitive_query_param(name: &str) -> bool {
    let low = name.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "token"
            | "key"
            | "api_key"
            | "apikey"
            | "secret"
            | "password"
            | "passwd"
            | "auth"
            | "access_token"
            | "id_token"
            | "refresh_token"
            | "session"
            | "session_id"
            | "sid"
            | "sig"
            | "signature"
            | "code"
            | "jwt"
            | "bearer"
            | "credential"
            | "credentials"
            | "x-amz-security-token"
    )
}

fn scrub_query_pairs(pairs: &str, count: &mut u32) -> String {
    pairs
        .split('&')
        .map(|part| {
            if let Some((k, _v)) = part.split_once('=') {
                if is_sensitive_query_param(k) {
                    *count += 1;
                    return format!("{k}=[REDACTED_SECRET]");
                }
            }
            part.to_string()
        })
        .collect::<Vec<_>>()
        .join("&")
}

/// Redacts sensitive query/fragment parameters and secret patterns inside captured URLs.
pub fn scrub_url_secrets(url: &str) -> (String, u32) {
    let mut url_redacted = 0_u32;
    let (base_and_query, frag) = match url.split_once('#') {
        Some((before, f)) => (before, Some(f)),
        None => (url, None),
    };
    let rebuilt = match base_and_query.split_once('?') {
        Some((base, q)) => format!("{base}?{}", scrub_query_pairs(q, &mut url_redacted)),
        None => base_and_query.to_string(),
    };
    let rebuilt = match frag {
        Some(f) => {
            if f.contains('=') {
                format!("{rebuilt}#{}", scrub_query_pairs(f, &mut url_redacted))
            } else {
                format!("{rebuilt}#{f}")
            }
        }
        None => rebuilt,
    };
    let (final_url, body_redacted) = scrub_secrets_and_pii(&rebuilt);
    (final_url, url_redacted + body_redacted)
}

fn extract_host_and_path(raw: &str) -> Option<(String, String)> {
    let mut s = raw.trim().to_ascii_lowercase();
    if s.is_empty() {
        return None;
    }
    if let Some(idx) = s.find("://") {
        s = s[idx + 3..].to_string();
    }
    let split_idx = s.find(['/', '?', '#']).unwrap_or(s.len());
    let mut authority = &s[..split_idx];
    let rest = &s[split_idx..];
    if let Some(at_idx) = authority.rfind('@') {
        authority = &authority[at_idx + 1..];
    }
    let host_raw = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .unwrap_or(authority)
            .trim_start_matches('[')
    } else {
        authority.split(':').next().unwrap_or(authority)
    };
    let host = host_raw
        .trim_matches(|c: char| c == '.' || c.is_whitespace())
        .strip_prefix("www.")
        .unwrap_or_else(|| host_raw.trim_matches(|c: char| c == '.' || c.is_whitespace()));
    if host.is_empty() || host.contains(' ') {
        return None;
    }
    let path_only = rest.split(['?', '#']).next().unwrap_or("");
    Some((host.to_string(), path_only.to_string()))
}

fn wildcard_glob_match(pattern: &str, text: &str) -> bool {
    let pat_bytes = pattern.as_bytes();
    let txt_bytes = text.as_bytes();
    let (mut p, mut t) = (0usize, 0usize);
    let mut star_idx: Option<usize> = None;
    let mut match_idx = 0usize;

    while t < txt_bytes.len() {
        if p < pat_bytes.len() && pat_bytes[p] == txt_bytes[t] {
            p += 1;
            t += 1;
        } else if p < pat_bytes.len() && pat_bytes[p] == b'*' {
            star_idx = Some(p);
            match_idx = t;
            p += 1;
        } else if let Some(si) = star_idx {
            p = si + 1;
            match_idx += 1;
            t = match_idx;
        } else {
            return false;
        }
    }
    while p < pat_bytes.len() && pat_bytes[p] == b'*' {
        p += 1;
    }
    p == pat_bytes.len()
}

fn host_matches_rule_pattern(host_pat: &str, actual_host: &str) -> bool {
    let pat = host_pat.trim().to_ascii_lowercase();
    if pat.is_empty() {
        return false;
    }
    // Pattern like `*.banking.*` -> match any label `banking` or full glob
    if let Some(mid) = pat.strip_prefix("*.").and_then(|s| s.strip_suffix(".*")) {
        if !mid.is_empty() && !mid.contains('*') && !mid.contains('.') {
            return actual_host.split('.').any(|lbl| lbl == mid)
                || wildcard_glob_match(&pat, actual_host);
        }
    }
    // Pattern like `*.example.com` -> exact or subdomain match
    if let Some(sub) = pat.strip_prefix("*.") {
        if !sub.contains('*') {
            return actual_host == sub || actual_host.ends_with(&format!(".{sub}"));
        }
    }
    // Pattern like `*ing.de*` (generated by UI/seed around a dotted domain): enforce domain boundary
    if pat.starts_with('*') && pat.ends_with('*') {
        let inner = pat.trim_matches('*').trim_matches('.');
        let inner = inner.strip_prefix("www.").unwrap_or(inner);
        if inner.is_empty() {
            return false;
        }
        if inner.contains('.') && !inner.contains('*') {
            return actual_host == inner || actual_host.ends_with(&format!(".{inner}"));
        }
        return actual_host.contains(inner);
    }
    if pat.contains('*') {
        return wildcard_glob_match(&pat, actual_host);
    }
    let clean_dom = pat
        .trim_matches('.')
        .strip_prefix("www.")
        .unwrap_or_else(|| pat.trim_matches('.'));
    actual_host == clean_dom || actual_host.ends_with(&format!(".{clean_dom}"))
}

/// Host-aware domain & optional path matcher (never trusts query strings or arbitrary substrings).
pub fn domain_matches_pattern(pattern_list: &str, url_or_domain: &str) -> bool {
    let Some((actual_host, actual_path)) = extract_host_and_path(url_or_domain) else {
        return false;
    };
    for raw_part in pattern_list.split([',', '|']) {
        let mut p = raw_part.trim().to_ascii_lowercase();
        if p.is_empty() {
            continue;
        }
        if let Some(idx) = p.find("://") {
            p = p[idx + 3..].to_string();
        }
        if let Some((host_part, path_part)) = p.split_once('/') {
            let host_pat = host_part;
            let clean_path = format!(
                "/{}",
                path_part.trim_start_matches('/').trim_end_matches('*')
            );
            if !host_pat.is_empty()
                && host_matches_rule_pattern(host_pat, &actual_host)
                && (clean_path == "/" || actual_path.starts_with(&clean_path))
            {
                return true;
            }
        } else if host_matches_rule_pattern(&p, &actual_host) {
            return true;
        }
    }
    false
}

fn wildcard_or_list_match(pattern_list: &str, target: &str) -> bool {
    let target_low = target.to_lowercase();
    for raw_part in pattern_list.split([',', '|']) {
        let p = raw_part.trim().to_lowercase();
        if p.is_empty() {
            continue;
        }
        let cleaned = p.trim_matches('*');
        if !cleaned.is_empty() && target_low.contains(cleaned) {
            return true;
        }
    }
    false
}

fn app_matches_identifier(entry: &str, app_bundle_id: &str, app_name: &str) -> bool {
    let e = entry.trim().to_lowercase();
    if e.is_empty() {
        return false;
    }
    let bundle_low = app_bundle_id.trim().to_lowercase();
    let name_low = app_name.trim().to_lowercase();
    bundle_low == e
        || name_low == e
        || (!bundle_low.is_empty() && bundle_low.contains(&e))
        || (!name_low.is_empty() && name_low.contains(&e))
}

fn app_bundle_rule_matches(pattern_list: &str, app_bundle_id: &str, app_name: &str) -> bool {
    if wildcard_or_list_match(pattern_list, app_bundle_id)
        || wildcard_or_list_match(pattern_list, app_name)
    {
        return true;
    }
    let name_compact: String = app_name
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(|c| c.to_lowercase())
        .collect();
    if name_compact.len() < 4 {
        return false;
    }
    for raw_part in pattern_list.split([',', '|']) {
        let p = raw_part.trim().trim_matches('*').to_lowercase();
        if p.is_empty() {
            continue;
        }
        for seg in p.split('.') {
            if seg.len() >= 4
                && !matches!(
                    seg,
                    "apple" | "desktop" | "macos" | "client" | "helper" | "apps"
                )
                && seg == name_compact
            {
                return true;
            }
        }
    }
    false
}

pub fn check_privacy_gate(
    candidate: &RawContextCandidate,
    rules: &[PrivacyRule],
) -> Option<String> {
    check_privacy_gate_with_shield(candidate, rules, &PrivacyShieldSettings::default())
}

pub fn check_privacy_gate_with_shield(
    candidate: &RawContextCandidate,
    rules: &[PrivacyRule],
    shield: &PrivacyShieldSettings,
) -> Option<String> {
    if candidate.is_secure_field_focused {
        return Some("Sicheres Passwortfeld (AXSecureTextField) fokussiert".into());
    }

    // Explicit app_bundle exclusions in blocklist mode take precedence over heuristic private-window checks
    // so excluded apps like Safari report "Blockierte App-Regel: ..." accurately.
    if shield.capture_mode != "only_included" {
        for rule in rules
            .iter()
            .filter(|r| r.is_enabled && r.kind == "app_bundle")
        {
            if app_bundle_rule_matches(&rule.pattern, &candidate.app_bundle_id, &candidate.app_name)
            {
                return Some(format!("Blockierte App-Regel: {}", rule.description));
            }
        }
    }

    if candidate.is_private_browsing {
        return Some("Privates / Inkognito-Browserfenster erkannt".into());
    }

    // Window-title rules always apply regardless of capture mode
    for rule in rules
        .iter()
        .filter(|r| r.is_enabled && r.kind == "window_title")
    {
        if wildcard_or_list_match(&rule.pattern, &candidate.window_title) {
            return Some(format!("Blockierter Fenstertitel: {}", rule.description));
        }
    }

    if shield.capture_mode == "only_included" {
        let app_allowed = shield
            .included_apps
            .iter()
            .any(|inc| app_matches_identifier(inc, &candidate.app_bundle_id, &candidate.app_name));
        if !app_allowed {
            return Some(format!(
                "App „{}“ ist im Modus „Nur ausgewählte Apps“ ausgeschlossen",
                candidate.app_name
            ));
        }
        if let Some(ref url) = candidate.browser_url {
            // Respect any explicitly enabled domain block rule
            for rule in rules
                .iter()
                .filter(|r| r.is_enabled && r.kind == "domain_pattern")
            {
                if domain_matches_pattern(&rule.pattern, url) {
                    return Some(format!("Blockierte Domain-Regel: {}", rule.description));
                }
            }
            // In allowlist mode, fail closed when no website domains are included
            let dom_allowed = shield
                .included_domains
                .iter()
                .any(|dom| domain_matches_pattern(dom, url));
            if !dom_allowed {
                return Some(format!(
                    "Website ist im Modus „Nur ausgewählte Apps“ ausgeschlossen ({url})"
                ));
            }
        }
        return None;
    }

    // Default mode: "all_except_excluded" (blocklist) remaining domain_pattern rules
    for rule in rules
        .iter()
        .filter(|r| r.is_enabled && r.kind == "domain_pattern")
    {
        if let Some(ref url) = candidate.browser_url {
            if domain_matches_pattern(&rule.pattern, url) {
                return Some(format!("Blockierte Domain-Regel: {}", rule.description));
            }
        }
    }
    None
}

fn token_jaccard_similarity(a: &str, b: &str) -> f32 {
    let set_a: HashSet<&str> = a
        .split_whitespace()
        .filter(|t| t.len() >= 3)
        .take(200)
        .collect();
    let set_b: HashSet<&str> = b
        .split_whitespace()
        .filter(|t| t.len() >= 3)
        .take(200)
        .collect();
    if set_a.is_empty() && set_b.is_empty() {
        return 1.0;
    }
    let inter = set_a.intersection(&set_b).count() as f32;
    let union = set_a.union(&set_b).count() as f32;
    if union == 0.0 {
        0.0
    } else {
        inter / union
    }
}

pub fn score_relevance_and_project(
    app_name: &str,
    window_title: &str,
    browser_url: Option<&str>,
    scrubbed_text: &str,
    dwell_ms: u64,
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> (f32, Option<String>) {
    let combined_lower = format!(
        "{} {} {} {}",
        app_name,
        window_title,
        browser_url.unwrap_or(""),
        scrubbed_text
    )
    .to_lowercase();

    let unique_words: HashSet<&str> = scrubbed_text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 3)
        .collect();

    // Base score from information density (include title + URL + visible text)
    let title_words: usize = window_title
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| w.len() >= 2)
        .count();
    let effective_words = unique_words.len().max(title_words);
    let density_score = ((effective_words as f32) / 50.0).clamp(0.08, 0.55);

    // Productive app / browser URL bonus so normal desktop work windows aren't dropped on first 4s tick
    let app_low = app_name.to_lowercase();
    let productive_bonus = if browser_url.is_some()
        || [
            "code",
            "cursor",
            "xcode",
            "terminal",
            "iterm",
            "warp",
            "ghostty",
            "chrome",
            "safari",
            "arc",
            "brave",
            "edge",
            "firefox",
            "dia",
            "slack",
            "teams",
            "zoom",
            "notion",
            "obsidian",
            "linear",
            "figma",
            "mail",
            "notes",
            "notizen",
            "word",
            "excel",
            "powerpoint",
            "pages",
            "keynote",
            "numbers",
            "outlook",
            "calendar",
            "kalender",
            "github",
            "zed",
            "intellij",
            "postman",
        ]
        .iter()
        .any(|k| app_low.contains(k))
    {
        0.12_f32
    } else {
        0.04_f32
    };

    // Dwell duration bonus (up to +0.20)
    let dwell_bonus = ((dwell_ms as f32) / 150_000.0).clamp(0.0, 0.20);

    let mut matched_project: Option<String> = None;
    let mut domain_bonus = 0.0_f32;

    for proj in &profile.active_projects {
        if !proj.is_empty() && combined_lower.contains(&proj.to_lowercase()) {
            matched_project = Some(proj.clone());
            domain_bonus += 0.18;
            break;
        }
    }

    for voc in vocabulary {
        if combined_lower.contains(&voc.term.to_lowercase()) {
            domain_bonus += 0.06;
            if matched_project.is_none() {
                matched_project = voc.project_tag.clone();
            }
        }
    }

    let score =
        (density_score + productive_bonus + dwell_bonus + domain_bonus.min(0.30)).clamp(0.10, 0.99);
    (score, matched_project)
}

const MAX_CONTEXT_TEXT_BYTES: usize = 32 * 1024;

fn truncate_utf8_bytes(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    let mut out = s[..end].to_string();
    out.push('…');
    out
}

/// Runs the full 3-stage context pipeline (Privacy Gate -> Dedup & Noise -> Relevance Scoring).
pub fn evaluate_context_candidate(
    candidate: RawContextCandidate,
    previous: Option<&ContextSnapshot>,
    rules: &[PrivacyRule],
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> FilterDecision {
    evaluate_context_candidate_with_shield(
        candidate,
        previous,
        rules,
        &PrivacyShieldSettings::default(),
        profile,
        vocabulary,
    )
}

/// Runs the full 3-stage context pipeline honoring Littlebird-style Privacy Shield capture mode
/// (`all_except_excluded` vs `only_included`) and password/card scrubbing preference.
pub fn evaluate_context_candidate_with_shield(
    candidate: RawContextCandidate,
    previous: Option<&ContextSnapshot>,
    rules: &[PrivacyRule],
    shield: &PrivacyShieldSettings,
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> FilterDecision {
    // Stage 1: Privacy & Security Gate
    if let Some(reason) = check_privacy_gate_with_shield(&candidate, rules, shield) {
        return FilterDecision::BlockedByPrivacy { reason };
    }

    let (scrubbed_text_raw, text_redacted) = if shield.scrub_secrets_enabled {
        scrub_secrets_and_pii(&candidate.visible_text)
    } else {
        (candidate.visible_text.clone(), 0)
    };
    let scrubbed_text = truncate_utf8_bytes(&scrubbed_text_raw, MAX_CONTEXT_TEXT_BYTES);

    let (scrubbed_title, title_redacted) = if shield.scrub_secrets_enabled {
        scrub_secrets_and_pii(&candidate.window_title)
    } else {
        (candidate.window_title.clone(), 0)
    };
    let (scrubbed_url, url_redacted) = match (&candidate.browser_url, shield.scrub_secrets_enabled)
    {
        (Some(u), true) => {
            let (su, cnt) = scrub_url_secrets(u);
            (Some(su), cnt)
        }
        (Some(u), false) => (Some(u.clone()), 0),
        (None, _) => (None, 0),
    };
    let redacted_count = text_redacted
        .saturating_add(title_redacted)
        .saturating_add(url_redacted);

    // Stage 2: Noise & Transient Switch Filter
    if candidate.dwell_ms < 3_000 {
        return FilterDecision::DroppedAsNoise {
            reason: format!(
                "Kurzer Fokuswechsel ({} ms < 3000 ms Mindestverweildauer)",
                candidate.dwell_ms
            ),
        };
    }

    let alpha_chars = scrubbed_text
        .chars()
        .filter(|c| c.is_alphanumeric())
        .count();
    let has_meaningful_title = scrubbed_title.trim().len() >= 4;
    if alpha_chars < 10 && !has_meaningful_title && scrubbed_url.is_none() {
        return FilterDecision::DroppedAsNoise {
            reason: "Zu geringe Informationsdichte (leeres Fenster / System-UI)".into(),
        };
    }

    let dhash_hex = format!("{:016x}", candidate.dhash_u64);
    if let Some(prev) = previous {
        if prev.app_bundle_id == candidate.app_bundle_id && prev.window_title == scrubbed_title {
            let prev_dhash = u64::from_str_radix(&prev.dhash_hex, 16).unwrap_or(0);
            let visual_similar = prev_dhash != 0
                && candidate.dhash_u64 != 0
                && dhash_hamming_distance(prev_dhash, candidate.dhash_u64) < 5;
            let text_sim = token_jaccard_similarity(&prev.extracted_text, &scrubbed_text);
            let ocr_retained = prev.extraction_method == ExtractionMethod::VisionOcr
                && candidate.extraction_method != ExtractionMethod::VisionOcr
                && prev.browser_url == scrubbed_url
                && scrubbed_text.chars().count() < 120
                && prev.extracted_text.chars().count() > scrubbed_text.chars().count();
            if visual_similar || text_sim > 0.90 || ocr_retained {
                return FilterDecision::MergedDuplicate {
                    previous_snapshot_id: prev.id.clone(),
                    added_dwell_ms: candidate.dwell_ms,
                };
            }
        }
    }

    // Stage 3: Semantic Relevance Scoring & Project Attribution
    let (relevance_score, project_tag) = score_relevance_and_project(
        &candidate.app_name,
        &scrubbed_title,
        scrubbed_url.as_deref(),
        &scrubbed_text,
        candidate.dwell_ms,
        profile,
        vocabulary,
    );

    if relevance_score < 0.20 {
        return FilterDecision::DroppedAsNoise {
            reason: format!("Relevanz-Score zu niedrig ({relevance_score:.2})"),
        };
    }

    FilterDecision::Accepted {
        snapshot: Box::new(ContextSnapshot {
            id: format!("snap_{}", uuid::Uuid::new_v4().simple()),
            captured_at: Utc::now(),
            app_bundle_id: candidate.app_bundle_id,
            app_name: candidate.app_name,
            window_title: scrubbed_title,
            browser_url: scrubbed_url,
            dwell_ms: candidate.dwell_ms,
            dhash_hex,
            extracted_text: scrubbed_text,
            extraction_method: candidate.extraction_method,
            relevance_score,
            project_tag,
            redacted_secrets_count: redacted_count,
            episode_id: None,
        }),
    }
}

/// Interactive preview helper for testing the Privacy Gate & Secret Scrubber from the UI.
pub fn preview_filter_on_sample(
    app_name: &str,
    window_title: &str,
    browser_url: Option<&str>,
    raw_text: &str,
    rules: &[PrivacyRule],
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> ScrubberPreview {
    preview_filter_on_sample_with_shield(
        app_name,
        window_title,
        browser_url,
        raw_text,
        rules,
        &PrivacyShieldSettings::default(),
        profile,
        vocabulary,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn preview_filter_on_sample_with_shield(
    app_name: &str,
    window_title: &str,
    browser_url: Option<&str>,
    raw_text: &str,
    rules: &[PrivacyRule],
    shield: &PrivacyShieldSettings,
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> ScrubberPreview {
    let candidate = RawContextCandidate {
        app_bundle_id: app_name.to_lowercase(),
        app_name: app_name.to_string(),
        window_title: window_title.to_string(),
        browser_url: browser_url.map(|s| s.to_string()),
        dwell_ms: 15_000,
        dhash_u64: 0x9988776655443322,
        visible_text: raw_text.to_string(),
        extraction_method: ExtractionMethod::Accessibility,
        is_private_browsing: false,
        is_secure_field_focused: false,
    };
    let block_reason = check_privacy_gate_with_shield(&candidate, rules, shield);
    let (scrubbed_text, redacted_secrets_count) = if shield.scrub_secrets_enabled {
        scrub_secrets_and_pii(raw_text)
    } else {
        (raw_text.to_string(), 0)
    };
    let (relevance_score, matched_project) = score_relevance_and_project(
        app_name,
        window_title,
        browser_url,
        &scrubbed_text,
        15_000,
        profile,
        vocabulary,
    );
    ScrubberPreview {
        blocked: block_reason.is_some(),
        block_reason,
        scrubbed_text,
        redacted_secrets_count,
        relevance_score,
        matched_project,
    }
}

/// Evaluates safe clipboard capture (ignoring concealed password manager types and duplicates).
pub fn evaluate_clipboard_capture(
    source_app: &str,
    raw_text: &str,
    is_concealed: bool,
    last_hash: Option<&str>,
    rules: &[PrivacyRule],
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> Option<ClipboardItem> {
    evaluate_clipboard_capture_with_shield(
        source_app,
        raw_text,
        is_concealed,
        last_hash,
        rules,
        &PrivacyShieldSettings::default(),
        profile,
        vocabulary,
    )
}

fn extract_http_urls(text: &str) -> Vec<&str> {
    text.split_whitespace()
        .filter_map(|tok| {
            let trimmed = tok.trim_matches(|c: char| "<>\"'()[]{}".contains(c));
            if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
                Some(trimmed)
            } else {
                None
            }
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_clipboard_capture_with_shield(
    source_app: &str,
    raw_text: &str,
    is_concealed: bool,
    last_hash: Option<&str>,
    rules: &[PrivacyRule],
    shield: &PrivacyShieldSettings,
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> Option<ClipboardItem> {
    evaluate_clipboard_capture_with_bundle_and_shield(
        source_app,
        "",
        raw_text,
        is_concealed,
        last_hash,
        rules,
        shield,
        profile,
        vocabulary,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_clipboard_capture_with_bundle_and_shield(
    source_app: &str,
    source_bundle_id: &str,
    raw_text: &str,
    is_concealed: bool,
    last_hash: Option<&str>,
    rules: &[PrivacyRule],
    shield: &PrivacyShieldSettings,
    profile: &UserProfile,
    vocabulary: &[VocabularyEntry],
) -> Option<ClipboardItem> {
    let trimmed = raw_text.trim();
    if is_concealed || trimmed.len() < 4 {
        return None;
    }

    // Enforce window_title rules (e.g. .env.production, id_ed25519) on clipboard snippets too
    for rule in rules
        .iter()
        .filter(|r| r.is_enabled && r.kind == "window_title")
    {
        if wildcard_or_list_match(&rule.pattern, trimmed) {
            return None;
        }
    }

    let urls = extract_http_urls(trimmed);
    for rule in rules
        .iter()
        .filter(|r| r.is_enabled && r.kind == "domain_pattern")
    {
        if urls
            .iter()
            .any(|u| domain_matches_pattern(&rule.pattern, u))
        {
            return None;
        }
    }

    if shield.capture_mode == "only_included" {
        let allowed = shield
            .included_apps
            .iter()
            .any(|inc| app_matches_identifier(inc, source_bundle_id, source_app));
        if !allowed {
            return None;
        }
        if !urls.is_empty()
            && !urls.iter().all(|u| {
                shield
                    .included_domains
                    .iter()
                    .any(|dom| domain_matches_pattern(dom, u))
            })
        {
            return None;
        }
    } else {
        for rule in rules
            .iter()
            .filter(|r| r.is_enabled && r.kind == "app_bundle")
        {
            if app_bundle_rule_matches(&rule.pattern, source_bundle_id, source_app) {
                return None;
            }
        }
    }

    let (scrubbed, _) = if shield.scrub_secrets_enabled {
        if urls.len() == 1 && trimmed == urls[0] {
            scrub_url_secrets(trimmed)
        } else {
            scrub_secrets_and_pii(trimmed)
        }
    } else {
        (trimmed.to_string(), 0)
    };
    if scrubbed == "[REDACTED_SECRET]" || scrubbed == "[REDACTED_CARD]" {
        return None;
    }

    let hash = hex::encode(&Sha256::digest(scrubbed.as_bytes())[..8]);
    if last_hash.map(|h| h == hash).unwrap_or(false) {
        return None;
    }

    let kind = if scrubbed.starts_with("http://") || scrubbed.starts_with("https://") {
        "url"
    } else if scrubbed.contains("fn ")
        || scrubbed.contains("const ")
        || scrubbed.contains('{')
        || scrubbed.contains("SELECT ")
    {
        "code_snippet"
    } else {
        "text"
    };

    let (score, project_tag) = score_relevance_and_project(
        source_app,
        "Clipboard",
        None,
        &scrubbed,
        10_000,
        profile,
        vocabulary,
    );

    Some(ClipboardItem {
        id: format!("clip_{}", uuid::Uuid::new_v4().simple()),
        captured_at: Utc::now(),
        source_app: source_app.to_string(),
        content_kind: kind.to_string(),
        text_preview: scrubbed.chars().take(480).collect(),
        content_hash: hash,
        relevance_score: score,
        project_tag,
    })
}

/// Compacts a slice of recent snapshots into a coherent ContextEpisode summary.
pub fn compact_snapshots_to_episode(snapshots: &[ContextSnapshot]) -> Option<ContextEpisode> {
    if snapshots.is_empty() {
        return None;
    }
    let started_at = snapshots
        .iter()
        .map(|s| s.captured_at)
        .min()
        .unwrap_or_else(Utc::now);
    let ended_at = snapshots
        .iter()
        .map(|s| s.captured_at)
        .max()
        .unwrap_or_else(Utc::now);

    let mut apps: Vec<String> = Vec::new();
    let mut seen_apps: HashSet<String> = HashSet::new();
    let mut urls: Vec<String> = Vec::new();
    let mut seen_urls: HashSet<String> = HashSet::new();
    let mut titles: Vec<String> = Vec::new();
    let mut seen_titles: HashSet<String> = HashSet::new();
    let mut project_tag: Option<String> = None;
    let mut score_sum = 0.0_f32;

    for s in snapshots {
        if seen_apps.insert(s.app_name.clone()) {
            apps.push(s.app_name.clone());
        }
        if let Some(ref u) = s.browser_url {
            if seen_urls.insert(u.clone()) {
                urls.push(u.clone());
            }
        }
        if titles.len() < 4 && seen_titles.insert(s.window_title.clone()) {
            titles.push(s.window_title.clone());
        }
        if project_tag.is_none() && s.project_tag.is_some() {
            project_tag = s.project_tag.clone();
        }
        score_sum += s.relevance_score;
    }

    let avg_score = (score_sum / (snapshots.len() as f32)).clamp(0.2, 0.99);
    let title = match &project_tag {
        Some(proj) => format!("{proj}: Fokus in {}", apps.join(" & ")),
        None => format!("Arbeitsphase in {}", apps.join(", ")),
    };
    let summary = format!(
        "Aktive Themen: {}. Erfasste Quellen ({} Snapshots) über {}.",
        titles.join(" · "),
        snapshots.len(),
        apps.join(", ")
    );

    Some(ContextEpisode {
        id: format!("ep_{}", uuid::Uuid::new_v4().simple()),
        started_at,
        ended_at,
        title,
        summary,
        primary_apps: apps,
        urls,
        project_tag,
        importance_score: avg_score,
        snapshot_count: snapshots.len() as u32,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn privacy_gate_blocks_1password_and_scrubs_api_keys() {
        let rules = vec![PrivacyRule {
            id: "r1".into(),
            kind: "app_bundle".into(),
            pattern: "com.1password.1password".into(),
            description: "1Password".into(),
            is_enabled: true,
            is_builtin: true,
        }];
        let profile = UserProfile::default();

        let blocked = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "com.1password.1password".into(),
                app_name: "1Password".into(),
                window_title: "Tresor".into(),
                browser_url: None,
                dwell_ms: 10_000,
                dhash_u64: 1234,
                visible_text: "Master Password".into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &rules,
            &profile,
            &[],
        );
        assert!(matches!(blocked, FilterDecision::BlockedByPrivacy { .. }));

        let (scrubbed, count) = scrub_secrets_and_pii(
            "Testing token sk-ant-api03-1234567890abcdefghij and ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ1234 in config",
        );
        assert_eq!(count, 2);
        assert!(!scrubbed.contains("sk-ant-"));
        assert!(!scrubbed.contains("ghp_"));
        assert!(scrubbed.contains("[REDACTED_SECRET]"));
    }

    #[test]
    fn deduplicates_identical_window_snapshots() {
        let profile = UserProfile::default();
        let first = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "com.cursor".into(),
                app_name: "Cursor".into(),
                window_title: "backtext — server.rs".into(),
                browser_url: None,
                dwell_ms: 8_000,
                dhash_u64: 0xAABBCCDDEEFF0011,
                visible_text:
                    "Implementing Model Context Protocol tools for backtext agent memory layer"
                        .into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &profile,
            &[],
        );
        let FilterDecision::Accepted { snapshot } = first else {
            panic!("Expected first snapshot to be accepted");
        };

        let second = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "com.cursor".into(),
                app_name: "Cursor".into(),
                window_title: "backtext — server.rs".into(),
                browser_url: None,
                dwell_ms: 5_000,
                dhash_u64: 0xAABBCCDDEEFF0013, // only 1 bit diff!
                visible_text:
                    "Implementing Model Context Protocol tools for backtext agent memory layer"
                        .into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            Some(&snapshot),
            &[],
            &profile,
            &[],
        );
        assert!(matches!(second, FilterDecision::MergedDuplicate { .. }));
    }

    #[test]
    fn privacy_shield_allowlist_and_secret_toggle_work() {
        let profile = UserProfile::default();
        let shield = PrivacyShieldSettings {
            capture_mode: "only_included".into(),
            scrub_secrets_enabled: true,
            included_apps: vec!["Finder".into(), "com.apple.Safari".into()],
            included_domains: vec!["linear.app".into()],
        };

        // Unlisted app (WhatsApp) must be blocked in allowlist mode
        let blocked_app = evaluate_context_candidate_with_shield(
            RawContextCandidate {
                app_bundle_id: "net.whatsapp.WhatsApp".into(),
                app_name: "WhatsApp".into(),
                window_title: "Family Chat".into(),
                browser_url: None,
                dwell_ms: 9_000,
                dhash_u64: 0x11223344,
                visible_text: "Private message discussion about weekend dinner plans".into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &shield,
            &profile,
            &[],
        );
        assert!(matches!(
            blocked_app,
            FilterDecision::BlockedByPrivacy { .. }
        ));

        // Included browser on non-included domain is blocked
        let blocked_site = evaluate_context_candidate_with_shield(
            RawContextCandidate {
                app_bundle_id: "com.apple.Safari".into(),
                app_name: "Safari".into(),
                window_title: "Private Mail".into(),
                browser_url: Some("https://mail.google.com/mail/u/0".into()),
                dwell_ms: 9_000,
                dhash_u64: 0x22334455,
                visible_text: "Inbox threads and personal emails".into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &shield,
            &profile,
            &[],
        );
        assert!(matches!(
            blocked_site,
            FilterDecision::BlockedByPrivacy { .. }
        ));

        // Included browser on included domain is accepted & OTP/password are scrubbed
        let allowed = evaluate_context_candidate_with_shield(
            RawContextCandidate {
                app_bundle_id: "com.apple.Safari".into(),
                app_name: "Safari".into(),
                window_title: "Linear — Roadmap".into(),
                browser_url: Some("https://linear.app/team/issues".into()),
                dwell_ms: 9_000,
                dhash_u64: 0x33445566,
                visible_text: "Sprint ticket notes password=MySecret123 and OTP: 482910 confirmed"
                    .into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &shield,
            &profile,
            &[],
        );
        let FilterDecision::Accepted { snapshot } = allowed else {
            panic!("Expected allowed browser + domain to be accepted");
        };
        assert_eq!(snapshot.redacted_secrets_count, 2);
        assert!(!snapshot.extracted_text.contains("MySecret123"));
        assert!(!snapshot.extracted_text.contains("482910"));
    }

    #[test]
    fn scrubs_extended_secrets_urls_and_alphanumeric_iban() {
        let google_tok = ["AIza", "SyDummyGoogleKey1234567890abcdefghijk"].concat();
        let groq_tok = ["gsk", "_1234567890abcdefghijklmnop"].concat();
        let stripe_tok = ["rk", "_live_", "1234567890abcdefghijklmnop"].concat();
        let sample = format!(
            "OPENAI_API_KEY=custom_secret_val Bearer eyJhbGciOiJIUzI1NiJ9_abcdef postgres://admin:superpass123@db.internal:5432/prod {google_tok} {groq_tok} {stripe_tok} GB29 NWBK 6016 1331 9268 19"
        );
        let (scrubbed, count) = scrub_secrets_and_pii(&sample);
        assert!(
            count >= 7,
            "expected >= 7 redactions, got {count}: {scrubbed}"
        );
        assert!(!scrubbed.contains("custom_secret_val"));
        assert!(!scrubbed.contains("superpass123"));
        assert!(!scrubbed.contains(&google_tok[..6]));
        assert!(!scrubbed.contains(&groq_tok[..4]));
        assert!(!scrubbed.contains(&stripe_tok[..8]));
        assert!(!scrubbed.contains("GB29"));

        let (clean_url, ucnt) = scrub_url_secrets(
            "https://app.example.com/auth?token=secretTok&ok=1#access_token=fragTok",
        );
        assert_eq!(ucnt, 2);
        assert!(!clean_url.contains("secretTok"));
        assert!(!clean_url.contains("fragTok"));
        assert!(clean_url.contains("ok=1"));
    }

    #[test]
    fn domain_matching_is_host_scoped_and_empty_allowlist_fails_closed() {
        assert!(domain_matches_pattern(
            "*.banking.*",
            "https://online.banking.de/login"
        ));
        assert!(!domain_matches_pattern(
            "*.banking.*",
            "https://evilbanking.com/login"
        ));
        assert!(domain_matches_pattern(
            "*sparkasse*",
            "https://www.sparkasse-koeln.de/"
        ));
        assert!(!domain_matches_pattern(
            "*sparkasse*",
            "https://evil.com/phish?q=sparkasse"
        ));
        assert!(domain_matches_pattern(
            "*ing.de*",
            "https://www.ing.de/konto"
        ));
        assert!(!domain_matches_pattern(
            "*ing.de*",
            "https://something.de/foo"
        ));
        assert!(domain_matches_pattern(
            "*stripe.com/settings*",
            "https://dashboard.stripe.com/settings/keys"
        ));
        assert!(!domain_matches_pattern(
            "*stripe.com/settings*",
            "https://dashboard.stripe.com/docs"
        ));

        let shield = PrivacyShieldSettings {
            capture_mode: "only_included".into(),
            scrub_secrets_enabled: true,
            included_apps: vec!["com.apple.Safari".into()],
            included_domains: vec![],
        };
        let blocked = evaluate_context_candidate_with_shield(
            RawContextCandidate {
                app_bundle_id: "com.apple.Safari".into(),
                app_name: "Safari".into(),
                window_title: "Any Page".into(),
                browser_url: Some("https://example.com/".into()),
                dwell_ms: 8_000,
                dhash_u64: 0x1122,
                visible_text: "Some page content longer than ten chars".into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &shield,
            &UserProfile::default(),
            &[],
        );
        assert!(matches!(blocked, FilterDecision::BlockedByPrivacy { .. }));
    }

    #[test]
    fn zero_dhash_does_not_falsely_merge_distinct_text_and_clipboard_checks_rules() {
        let profile = UserProfile::default();
        let first = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "com.test.app".into(),
                app_name: "Notes".into(),
                window_title: "Scratch".into(),
                browser_url: None,
                dwell_ms: 8_000,
                dhash_u64: 0,
                visible_text: "First completely unrelated note discussing alpha architecture"
                    .into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &profile,
            &[],
        );
        let FilterDecision::Accepted { snapshot } = first else {
            panic!("expected accepted");
        };
        let second = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "com.test.app".into(),
                app_name: "Notes".into(),
                window_title: "Scratch".into(),
                browser_url: None,
                dwell_ms: 8_000,
                dhash_u64: 0,
                visible_text: "Second distinct topic covering beta financial quarterly projections"
                    .into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            Some(&snapshot),
            &[],
            &profile,
            &[],
        );
        assert!(matches!(second, FilterDecision::Accepted { .. }));

        let rules = vec![PrivacyRule {
            id: "dom_bank".into(),
            kind: "domain_pattern".into(),
            pattern: "*.banking.*".into(),
            description: "Banking".into(),
            is_enabled: true,
            is_builtin: false,
        }];
        let blocked_clip = evaluate_clipboard_capture(
            "com.apple.Safari",
            "https://portal.banking.com/transfer",
            false,
            None,
            &rules,
            &profile,
            &[],
        );
        assert!(blocked_clip.is_none());
    }

    #[test]
    fn excluded_app_clipboard_blocks_safari_and_sparse_ax_merges_after_ocr() {
        let profile = UserProfile::default();
        let shield = PrivacyShieldSettings::default();
        let safari_rule = vec![PrivacyRule {
            id: "rule_safari".into(),
            kind: "app_bundle".into(),
            pattern: "com.apple.Safari".into(),
            description: "Safari".into(),
            is_enabled: true,
            is_builtin: false,
        }];

        // Explicit bundle rule reports "Blockierte App-Regel" even if heuristic private browsing was set
        let block_msg = check_privacy_gate_with_shield(
            &RawContextCandidate {
                app_bundle_id: "com.apple.Safari".into(),
                app_name: "Safari".into(),
                window_title: "Privat — Startseite".into(),
                browser_url: None,
                dwell_ms: 4_000,
                dhash_u64: 0,
                visible_text: "Text".into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: true,
                is_secure_field_focused: false,
            },
            &safari_rule,
            &shield,
        )
        .unwrap();
        assert!(block_msg.starts_with("Blockierte App-Regel"));

        // Clipboard from Safari is blocked whether source_bundle_id is supplied or only source_app is "Safari"
        assert!(evaluate_clipboard_capture_with_bundle_and_shield(
            "Safari",
            "com.apple.Safari",
            "Kopierter Safari-Text",
            false,
            None,
            &safari_rule,
            &shield,
            &profile,
            &[],
        )
        .is_none());
        assert!(evaluate_clipboard_capture_with_bundle_and_shield(
            "Safari",
            "",
            "Kopierter Safari-Text",
            false,
            None,
            &safari_rule,
            &shield,
            &profile,
            &[],
        )
        .is_none());

        // Sparse-AX tick (< 120 chars) on the same window after a VisionOcr snapshot merges instead of adding a stub
        let ocr_first = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "org.mozilla.firefox".into(),
                app_name: "Firefox".into(),
                window_title: "Architecture RFC".into(),
                browser_url: Some("https://github.com/org/repo".into()),
                dwell_ms: 4_000,
                dhash_u64: 0x1122334455667788,
                visible_text: "Detailed architecture review discussing backtext ambient context validation and Vision OCR quality across Firefox and Preview windows.".into(),
                extraction_method: ExtractionMethod::VisionOcr,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            None,
            &[],
            &profile,
            &[],
        );
        let FilterDecision::Accepted { snapshot: ocr_snap } = ocr_first else {
            panic!("expected OCR snapshot to be accepted");
        };
        let subsequent_sparse_ax = evaluate_context_candidate(
            RawContextCandidate {
                app_bundle_id: "org.mozilla.firefox".into(),
                app_name: "Firefox".into(),
                window_title: "Architecture RFC".into(),
                browser_url: Some("https://github.com/org/repo".into()),
                dwell_ms: 8_000,
                dhash_u64: 0,
                visible_text: "Firefox toolbar".into(),
                extraction_method: ExtractionMethod::Accessibility,
                is_private_browsing: false,
                is_secure_field_focused: false,
            },
            Some(&ocr_snap),
            &[],
            &profile,
            &[],
        );
        assert!(matches!(
            subsequent_sparse_ax,
            FilterDecision::MergedDuplicate { .. }
        ));
    }
}
