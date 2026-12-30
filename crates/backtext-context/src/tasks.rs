use backtext_core::{cosine_similarity, embed_text_local_256, ContextTask, UserProfile};
use chrono::{DateTime, Duration, Utc};
use regex::Regex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::OnceLock;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskSourceInput {
    pub id: String,
    pub source_kind_hint: Option<String>,
    pub app_bundle_id: String,
    pub app_name: String,
    pub window_title: String,
    pub browser_url: Option<String>,
    pub text: String,
    pub dwell_ms: u64,
    pub captured_at: DateTime<Utc>,
    pub project_tag: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrequalifiedTaskContext {
    pub input: TaskSourceInput,
    pub source_kind: String,
    pub cleaned_text: String,
    pub signal_score: f32,
    pub matched_signals: Vec<String>,
    pub has_user_reference: bool,
    pub has_self_commitment: bool,
    pub has_due_hint: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawTaskProposal {
    pub task: String,
    pub direction: String,
    pub evidence_quote: String,
    pub requester: Option<String>,
    pub due_hint: Option<String>,
    pub project_tag: Option<String>,
    pub raw_confidence: f32,
    pub rationale: String,
}

pub fn classify_task_source_kind(
    app_bundle_id: &str,
    app_name: &str,
    window_title: &str,
    browser_url: Option<&str>,
) -> &'static str {
    let bid = app_bundle_id.trim().to_ascii_lowercase();
    let app = app_name.trim().to_ascii_lowercase();
    let title = window_title.trim().to_ascii_lowercase();
    let url = browser_url.unwrap_or("").trim().to_ascii_lowercase();

    // Native Mail clients or webmail
    if matches!(
        bid.as_str(),
        "com.apple.mail"
            | "com.microsoft.outlook"
            | "com.readdle.smartemail-macos"
            | "org.mozilla.thunderbird"
            | "com.superhuman.electron"
            | "com.mimestream.mimestream"
            | "com.freron.mailmate"
    ) || app.contains("outlook")
        || app == "mail"
        || app.contains("spark")
        || app.contains("thunderbird")
        || app.contains("mimestream")
        || app.contains("superhuman")
        || url.contains("mail.google.com")
        || url.contains("outlook.office.com")
        || url.contains("outlook.live.com")
        || url.contains("fastmail.com")
        || url.contains("app.hey.com")
        || url.contains("proton.me/mail")
        || title.contains("posteingang")
        || title.contains("inbox - ")
    {
        return "email";
    }

    // Native Chat / Messenger or web messenger
    if matches!(
        bid.as_str(),
        "com.tinyspeck.slackmacgap"
            | "com.microsoft.teams"
            | "com.microsoft.teams2"
            | "com.apple.mobilesms"
            | "net.whatsapp.whatsapp"
            | "ru.keepcoder.telegram"
            | "com.hnc.discord"
            | "org.whispersystems.signal-desktop"
    ) || app.contains("slack")
        || app.contains("teams")
        || app == "messages"
        || app == "nachrichten"
        || app.contains("whatsapp")
        || app.contains("telegram")
        || app.contains("discord")
        || app.contains("signal")
        || url.contains("app.slack.com")
        || url.contains("teams.microsoft.com")
        || url.contains("teams.live.com")
        || url.contains("web.whatsapp.com")
        || url.contains("discord.com")
    {
        return "chat";
    }

    // Issue trackers / code review / project tools
    if url.contains("linear.app")
        || url.contains("atlassian.net/browse")
        || url.contains("atlassian.net/jira")
        || url.contains("github.com")
        || url.contains("gitlab.com")
        || url.contains("trello.com")
        || url.contains("app.asana.com")
        || url.contains("app.clickup.com")
        || app.contains("linear")
        || app.contains("jira")
    {
        return "issue";
    }

    // Notes / Docs / Wikis
    if matches!(
        bid.as_str(),
        "com.apple.notes"
            | "notion.id"
            | "md.obsidian"
            | "net.shinyfrog.bear"
            | "com.lukilabs.lukiapp"
    ) || app == "notizen"
        || app == "notes"
        || app.contains("notion")
        || app.contains("obsidian")
        || app.contains("craft")
        || app.contains("bear")
        || url.contains("notion.so")
        || url.contains("docs.google.com")
        || url.contains("atlassian.net/wiki")
        || url.contains("coda.io")
    {
        return "doc";
    }

    "other"
}

pub fn strip_email_quotes_and_signatures(text: &str) -> String {
    static REPLY_HDR_RE: OnceLock<Regex> = OnceLock::new();
    let reply_re = REPLY_HDR_RE.get_or_init(|| {
        Regex::new(r"(?i)^(am\s+.{3,60}\s+schrieb\s+.+:|on\s+.{3,60}\s+wrote:|-{4,}\s*(original message|ursprüngliche nachricht)\s*-{4,}|_{8,}|von:\s+.+\s*gesendet:\s+)")
            .expect("valid reply header regex")
    });

    static SIG_START_RE: OnceLock<Regex> = OnceLock::new();
    let sig_re = SIG_START_RE.get_or_init(|| {
        Regex::new(r"(?i)^(mit freundlichen grüßen|viele grüße|beste grüße|liebe grüße|best regards|kind regards|regards|sent from my iphone|von meinem iphone gesendet|gesendet von outlook)\b")
            .expect("valid signature regex")
    });

    let lines: Vec<&str> = text.lines().collect();
    let mut kept: Vec<&str> = Vec::with_capacity(lines.len());

    for (idx, &raw_line) in lines.iter().enumerate() {
        let trimmed = raw_line.trim();
        if trimmed.starts_with('>') || trimmed.starts_with("|>") {
            continue;
        }
        if reply_re.is_match(trimmed) {
            if kept.is_empty() {
                continue;
            }
            break;
        }
        if raw_line == "-- " || trimmed == "--" {
            break;
        }
        if sig_re.is_match(trimmed) && lines.len().saturating_sub(idx) <= 7 {
            break;
        }
        kept.push(raw_line.trim_end());
    }

    kept.join("\n").trim().to_string()
}

fn user_identity_tokens(profile: &UserProfile) -> Vec<String> {
    let mut tokens: Vec<String> = Vec::new();
    let display = profile.display_name.trim().to_lowercase();
    if display.chars().count() >= 2 && display != "du" && display != "ich" {
        tokens.push(display.clone());
        let parts: Vec<&str> = display.split_whitespace().collect();
        if let Some(first) = parts.first() {
            if first.chars().count() >= 3 {
                tokens.push((*first).to_string());
                tokens.push(format!("@{first}"));
            }
        }
        if parts.len() > 1 {
            if let Some(last) = parts.last() {
                if last.chars().count() >= 3 && *last != "du" && *last != "ich" {
                    tokens.push((*last).to_string());
                }
            }
        }
    }
    if let Some(ref email) = profile.email {
        if let Some(local) = email.trim().to_lowercase().split('@').next() {
            if local.chars().count() >= 3 {
                tokens.push(local.to_string());
                tokens.push(format!("@{local}"));
                for seg in local.split(['.', '_', '-']) {
                    if seg.chars().count() >= 3 {
                        tokens.push(seg.to_string());
                    }
                }
            }
        }
    }
    tokens.sort();
    tokens.dedup();
    tokens
}

fn contains_user_reference(lower_text: &str, user_tokens: &[String]) -> bool {
    user_tokens.iter().any(|tok| {
        if tok.starts_with('@') {
            lower_text.contains(tok.as_str())
        } else {
            let pat = format!(r"\b{}\b", regex::escape(tok));
            Regex::new(&pat)
                .map(|re| re.is_match(lower_text))
                .unwrap_or_else(|_| lower_text.contains(tok.as_str()))
        }
    })
}

fn has_self_commitment_phrase(lower_text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(ich\s+(schicke|sende|prüfe|schaue|schau|übernehme|kümmere\s+mich|mache|erstelle|antworte|melde\s+mich|kläre|update|aktualisiere|übermittle|fertige|werde|muss\s+noch)|erinnere\s+mich|ich\s+hab\s+das\s+auf\s+dem\s+schirm|i('ll|\s+will)\s+(send|check|review|handle|prepare|update|share|reply|follow\s+up|look\s+into|take\s+care)|i\s+need\s+to|remind\s+me\s+to)\b",
        )
        .expect("valid self commitment regex")
    });
    re.is_match(lower_text)
}

fn has_direct_request_phrase(lower_text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(kannst\s+du(\s+mir|\s+uns)?|könntest\s+du(\s+mir|\s+uns)?|magst\s+du|würdest\s+du|wärst\s+du\s+so\s+(lieb|gut)|können\s+sie(\s+mir|\s+uns)?|könnten\s+sie(\s+mir|\s+uns)?|würden\s+sie(\s+mir|\s+uns)?|wären\s+sie\s+so\s+(freundlich|nett|gut)|darf\s+ich\s+(sie|dich)\s+bitten|ich\s+möchte\s+(sie|dich)\s+bitten|wäre\s+(es\s+möglich|super|toll|hilfreich),?\s+wenn\s+(du|sie)|bitte\s+(schick|send|prüf|gib|erstelle|ergänze|freigeben|schau|check)|bitte\s+(senden|schicken|prüfen|geben|erstellen|ergänzen|freigeben|schauen|bestätigen|übermitteln|aktualisieren)\s+sie|(senden|schicken|lassen|übermitteln|erstellen)\s+sie\s+(mir|uns)(\s+bitte)?|(ich|wir)\s+(bitte|bitten)(\s+sie|\s+dich)?\s+um|bitte\s+um\s+(?:die\s+)?(zusendung|übersendung|rückmeldung|prüfung|freigabe|bestätigung|kurze\s+info|ein\s+angebot|angebote)|um\s+(?:die\s+)?(zusendung|übersendung|erstellung|prüfung)\s+[^\n]{1,50}\s+(gebeten|bitten|bitte)|schau\s+dir\s+(bitte|mal)|gib\s+mir\s+(bitte\s+)?bescheid|sag\s+mir\s+(bitte\s+)?bescheid|could\s+you|can\s+you(\s+please)?|would\s+you(\s+please|mind|\s+be\s+able\s+to)?|please\s+(send|share|provide|prepare|review|check|update|approve|confirm|forward|submit)|kindly\s+(send|share|provide|review|confirm)|we\s+(kindly\s+)?ask\s+you\s+to|need\s+you\s+to|mind\s+taking\s+a\s+look)\b",
        )
        .expect("valid direct request regex")
    });
    re.is_match(lower_text)
}

fn has_assignment_phrase(lower_text: &str) -> bool {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| {
        Regex::new(
            r"(?i)(assigned\s+to|review\s+requested(\s+from)?|requested\s+your\s+review|zugewiesen\s+an|prüfer\s+angefragt|assignee:|^\s*-\s*\[\s\]|^\s*\[\s\]\s+|\btodo:\s+)",
        )
        .expect("valid assignment regex")
    });
    re.is_match(lower_text)
}

fn extract_due_hint(text: &str) -> Option<String> {
    static DUE_RE: OnceLock<Regex> = OnceLock::new();
    let re = DUE_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b((bis\s+(heute|morgen|übermorgen|eod|eow|montag|dienstag|mittwoch|donnerstag|freitag|nächste\s+woche|ende\s+der\s+woche|\d{1,2}\.\d{1,2}\.(?:\d{2,4})?|\d{4}-\d{2}-\d{2}))|(by\s+(today|tomorrow|eod|eow|cob|monday|tuesday|wednesday|thursday|friday|next\s+week|end\s+of\s+week|\d{4}-\d{2}-\d{2}))|(heute|morgen|übermorgen|today|tomorrow|eod|asap))\b",
        )
        .expect("valid due hint regex")
    });
    re.find(text).map(|m| m.as_str().trim().to_string())
}

pub fn prequalify_context_for_tasks(
    input: &TaskSourceInput,
    profile: &UserProfile,
    allowed_sources: &[String],
) -> Option<PrequalifiedTaskContext> {
    if allowed_sources.is_empty() {
        return None;
    }
    let source_kind = input
        .source_kind_hint
        .as_deref()
        .map(str::trim)
        .filter(|s| {
            matches!(
                *s,
                "email" | "chat" | "issue" | "doc" | "dictation" | "episode"
            )
        })
        .unwrap_or_else(|| {
            classify_task_source_kind(
                &input.app_bundle_id,
                &input.app_name,
                &input.window_title,
                input.browser_url.as_deref(),
            )
        })
        .to_string();

    if !allowed_sources.iter().any(|s| s == &source_kind) {
        return None;
    }

    if source_kind != "dictation" && input.dwell_ms < 8_000 {
        return None;
    }

    let cleaned_text = if source_kind == "email" || source_kind == "chat" {
        strip_email_quotes_and_signatures(&input.text)
    } else {
        input.text.trim().to_string()
    };

    let char_count = cleaned_text.chars().count();
    let word_count = cleaned_text.split_whitespace().count();
    if char_count < 16 || word_count < 3 {
        return None;
    }

    let combined_lower = format!(
        "{}\n{}\n{}",
        input.window_title,
        input.browser_url.as_deref().unwrap_or(""),
        cleaned_text
    )
    .to_lowercase();

    let user_tokens = user_identity_tokens(profile);
    let has_user_reference = contains_user_reference(&combined_lower, &user_tokens);
    let has_self_commitment = has_self_commitment_phrase(&combined_lower);
    let has_direct_req = has_direct_request_phrase(&combined_lower);
    let has_assignment = has_assignment_phrase(&combined_lower);
    let has_due_hint = extract_due_hint(&combined_lower).is_some();

    let mut signal_score: f32 = 0.0;
    let mut matched_signals: Vec<String> = Vec::new();

    if has_self_commitment {
        signal_score += 0.45;
        matched_signals.push("self_commitment".to_string());
    }
    if has_direct_req {
        signal_score += 0.38;
        matched_signals.push("direct_request".to_string());
    }
    if has_assignment {
        signal_score += 0.42;
        matched_signals.push("explicit_assignment".to_string());
    }
    if has_user_reference {
        signal_score += 0.20;
        matched_signals.push("user_reference".to_string());
    }
    if has_due_hint {
        signal_score += 0.15;
        matched_signals.push("due_hint".to_string());
    }
    if source_kind == "dictation" {
        signal_score += 0.10;
        matched_signals.push("user_dictation".to_string());
    }

    if signal_score < 0.35 {
        return None;
    }

    Some(PrequalifiedTaskContext {
        input: input.clone(),
        source_kind,
        cleaned_text,
        signal_score: signal_score.clamp(0.0, 1.0),
        matched_signals,
        has_user_reference,
        has_self_commitment,
        has_due_hint,
    })
}

fn is_completed_or_negative_sentence(lower_sentence: &str) -> bool {
    static NEG_RE: OnceLock<Regex> = OnceLock::new();
    let re = NEG_RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(habe\s+ich\s+(bereits|schon)|hab\s+ich\s+(bereits|schon)|bereits\s+(erledigt|geschickt|gesendet|geprüft|freigegeben)|schon\s+(erledigt|geschickt|gesendet|gemacht)|ist\s+(erledigt|abgeschlossen|fertig|gemerged)|already\s+(sent|done|completed|merged|reviewed|checked)|i\s+already|just\s+sent|vielen\s+dank\s+für\s+(die|das)|danke\s+für\s+die\s+rückmeldung|keine\s+aufgabe|no\s+action\s+needed|vielleicht\s+später|irgendwann\s+mal|someday|nice\s+to\s+have)\b",
        )
        .expect("valid negative task regex")
    });
    re.is_match(lower_sentence)
}

fn split_candidate_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for raw_line in text.lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            continue;
        }
        // Keep open markdown checklists intact as atomic candidates
        if trimmed.starts_with("- [ ]")
            || trimmed.starts_with("* [ ]")
            || trimmed.starts_with("[ ]")
        {
            out.push(trimmed.to_string());
            continue;
        }
        // Split prose lines cleanly on sentence boundaries
        let mut start = 0;
        let bytes = trimmed.as_bytes();
        for (idx, ch) in trimmed.char_indices() {
            if matches!(ch, '.' | '!' | '?') {
                let next_is_space_or_end = idx + ch.len_utf8() >= bytes.len()
                    || trimmed[idx + ch.len_utf8()..]
                        .chars()
                        .next()
                        .map(|c| c.is_whitespace())
                        .unwrap_or(true);
                // Don't split German dates like "14.12." or "3." inside numbers
                let prev_digit = idx > 0
                    && trimmed[..idx]
                        .chars()
                        .next_back()
                        .map(|c| c.is_ascii_digit())
                        .unwrap_or(false);
                if next_is_space_or_end && !(ch == '.' && prev_digit) {
                    let seg = trimmed[start..idx + ch.len_utf8()].trim();
                    if !seg.is_empty() {
                        out.push(seg.to_string());
                    }
                    start = idx + ch.len_utf8();
                }
            }
        }
        if start < trimmed.len() {
            let tail = trimmed[start..].trim();
            if !tail.is_empty() {
                out.push(tail.to_string());
            }
        }
    }
    out
}

fn clean_offline_task_phrase(raw: &str) -> String {
    let mut s = raw
        .trim()
        .trim_start_matches("- [ ]")
        .trim_start_matches("* [ ]")
        .trim_start_matches("[ ]")
        .trim_start_matches('-')
        .trim_start_matches('*')
        .trim()
        .to_string();

    static LEAD_STRIP_RE: OnceLock<Regex> = OnceLock::new();
    let strip_re = LEAD_STRIP_RE.get_or_init(|| {
        Regex::new(
            r"(?i)^(?:hey|hi|hallo|moin)\s+[^,:\n]{1,32}[,:\s]+|^(?:erinnere\s+mich(?:\s+daran)?(?:\s+noch)?(?:\s*,?\s*dass\s+ich)?\s*|remind\s+me\s+to\s+|todo:\s*)",
        )
        .expect("valid lead strip regex")
    });
    s = strip_re.replace(&s, "").trim().to_string();
    s = s.trim_end_matches(['.', '!', '?']).trim().to_string();
    if let Some(first) = s.chars().next() {
        let mut chars = s.chars();
        chars.next();
        s = format!("{}{}", first.to_uppercase(), chars.as_str());
    }
    s
}

pub fn extract_offline_high_confidence_tasks(
    preq: &PrequalifiedTaskContext,
    profile: &UserProfile,
) -> Vec<RawTaskProposal> {
    let user_tokens = user_identity_tokens(profile);
    let is_high_signal_channel =
        matches!(preq.source_kind.as_str(), "email" | "chat" | "dictation");
    let due_global = extract_due_hint(&preq.cleaned_text);
    let mut out = Vec::new();

    for sentence in split_candidate_sentences(&preq.cleaned_text) {
        let lower = sentence.to_lowercase();
        let word_count = sentence.split_whitespace().count();
        if word_count < 3 || sentence.chars().count() > 260 {
            continue;
        }
        if is_completed_or_negative_sentence(&lower) {
            continue;
        }

        let due_hint = extract_due_hint(&sentence).or_else(|| due_global.clone());
        let has_user_in_sentence = contains_user_reference(&lower, &user_tokens);
        let due_bonus: f32 = if due_hint.is_some() { 0.05 } else { 0.0 };

        // 1. Open markdown checklist item (`- [ ] ...`) in docs/issues/dictation
        if (sentence.starts_with("- [ ]")
            || sentence.starts_with("* [ ]")
            || sentence.starts_with("[ ]"))
            && matches!(preq.source_kind.as_str(), "doc" | "issue" | "dictation")
        {
            // Ignore checklist items explicitly delegated to another `@person` unless mentioning user
            if sentence.contains('@') && !has_user_in_sentence {
                continue;
            }
            let task = clean_offline_task_phrase(&sentence);
            if task.chars().count() >= 10 {
                out.push(RawTaskProposal {
                    task,
                    direction: "explicit_checklist".to_string(),
                    evidence_quote: sentence.clone(),
                    requester: None,
                    due_hint,
                    project_tag: preq.input.project_tag.clone(),
                    raw_confidence: (0.89 + due_bonus).min(0.95),
                    rationale: format!("Offene Checkliste in {} erkannt.", preq.input.app_name),
                });
            }
            continue;
        }

        // 2. Explicit ticket / PR assignment naming the user
        if preq.source_kind == "issue"
            && has_assignment_phrase(&lower)
            && (has_user_in_sentence || user_tokens.is_empty() && lower.contains("your review"))
        {
            let task = if preq.input.window_title.trim().len() >= 8 {
                format!("Prüfen: {}", preq.input.window_title.trim())
            } else {
                clean_offline_task_phrase(&sentence)
            };
            if task.chars().count() >= 10 {
                out.push(RawTaskProposal {
                    task,
                    direction: "assigned_to_me".to_string(),
                    evidence_quote: sentence.clone(),
                    requester: None,
                    due_hint,
                    project_tag: preq.input.project_tag.clone(),
                    raw_confidence: 0.90,
                    rationale: format!(
                        "Direkte Ticket-/Review-Zuweisung in {}.",
                        preq.input.app_name
                    ),
                });
            }
            continue;
        }

        // 3. Explicit self-commitment (dictation, email reply, chat)
        if has_self_commitment_phrase(&lower) && is_high_signal_channel {
            let task = clean_offline_task_phrase(&sentence);
            if task.chars().count() >= 10 {
                let base = if preq.source_kind == "dictation" {
                    0.91
                } else {
                    0.87
                };
                out.push(RawTaskProposal {
                    task,
                    direction: "self_commitment".to_string(),
                    evidence_quote: sentence.clone(),
                    requester: None,
                    due_hint,
                    project_tag: preq.input.project_tag.clone(),
                    raw_confidence: (base + due_bonus).min(0.96),
                    rationale: if preq.source_kind == "dictation" {
                        "Selbstformulierte Aufgabe aus eigenem Diktat.".to_string()
                    } else {
                        format!("Eigene Zusage in {} erkannt.", preq.input.app_name)
                    },
                });
            }
            continue;
        }

        // 4. Direct request addressed clearly to the user (or 1:1 email request addressed to reader)
        let delegated_to_third_party =
            sentence.contains('@') && !has_user_in_sentence && !preq.has_user_reference;
        let email_direct_to_reader = preq.source_kind == "email" && !delegated_to_third_party;
        if has_direct_request_phrase(&lower)
            && is_high_signal_channel
            && (has_user_in_sentence || preq.has_user_reference || email_direct_to_reader)
        {
            let task = clean_offline_task_phrase(&sentence);
            if task.chars().count() >= 10 {
                let base = if has_user_in_sentence || preq.has_user_reference {
                    0.89
                } else {
                    0.88
                };
                let score = base
                    + due_bonus
                    + if preq.input.dwell_ms >= 12_000 {
                        0.03
                    } else {
                        0.0
                    };
                out.push(RawTaskProposal {
                    task,
                    direction: "direct_request_to_me".to_string(),
                    evidence_quote: sentence.clone(),
                    requester: None,
                    due_hint,
                    project_tag: preq.input.project_tag.clone(),
                    raw_confidence: score.min(0.95),
                    rationale: format!(
                        "Direkte Anfrage an dich in {} erkannt.",
                        preq.input.app_name
                    ),
                });
            }
        }
    }

    out
}

fn normalize_for_grounding(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn is_evidence_grounded(evidence_quote: &str, source_text: &str) -> bool {
    let norm_quote = normalize_for_grounding(evidence_quote);
    let norm_source = normalize_for_grounding(source_text);
    if norm_quote.len() < 8 || norm_source.is_empty() {
        return false;
    }
    if norm_source.contains(&norm_quote) {
        return true;
    }
    let quote_tokens: Vec<&str> = norm_quote
        .split_whitespace()
        .filter(|t| t.len() >= 2)
        .take(24)
        .collect();
    if quote_tokens.len() < 3 {
        return false;
    }
    let matched = quote_tokens
        .iter()
        .filter(|t| norm_source.contains(**t))
        .count();
    (matched as f32) / (quote_tokens.len() as f32) >= 0.75
}

pub fn compute_task_fingerprint(
    source_kind: &str,
    source_app: &str,
    source_url: Option<&str>,
    window_title: &str,
    task_text: &str,
) -> String {
    let mut norm_tokens: Vec<String> = normalize_for_grounding(task_text)
        .split_whitespace()
        .filter(|t| t.len() >= 3)
        .map(str::to_string)
        .collect();
    norm_tokens.sort();
    norm_tokens.dedup();
    let url_host = source_url
        .and_then(|u| u.split("://").nth(1))
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .unwrap_or("");
    let src_key = if !url_host.is_empty() {
        url_host.to_lowercase()
    } else {
        format!(
            "{}:{}",
            source_app.trim().to_lowercase(),
            normalize_for_grounding(window_title)
        )
    };
    let canonical = format!("{source_kind}|{src_key}|{}", norm_tokens.join(" "));
    let digest = Sha256::digest(canonical.as_bytes());
    hex::encode(digest)
}

pub fn calibrate_and_validate_proposal(
    proposal: &RawTaskProposal,
    preq: &PrequalifiedTaskContext,
    extraction_mode: &str,
    profile: &UserProfile,
    existing_open_task_texts: &[String],
    min_confidence: f32,
    auto_accept: bool,
) -> Option<(ContextTask, Vec<f32>)> {
    if !matches!(
        proposal.direction.as_str(),
        "self_commitment" | "direct_request_to_me" | "assigned_to_me" | "explicit_checklist"
    ) {
        return None;
    }
    let clean_task = proposal
        .task
        .trim()
        .replace('\n', " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let task_chars = clean_task.chars().count();
    if !(10..=180).contains(&task_chars) {
        return None;
    }
    if !is_evidence_grounded(&proposal.evidence_quote, &preq.cleaned_text) {
        return None;
    }

    let calibrated = if extraction_mode == "hybrid_llm" {
        let llm_conf = proposal.raw_confidence.clamp(0.0, 1.0);
        let email_direct_prior = if preq.source_kind == "email"
            && proposal.direction == "direct_request_to_me"
            && preq.signal_score >= 0.35
        {
            0.48
        } else {
            0.0
        };
        let det_strength = (preq.signal_score
            + email_direct_prior
            + if proposal.due_hint.is_some() {
                0.10
            } else {
                0.0
            }
            + if preq.has_user_reference { 0.08 } else { 0.0 })
        .clamp(0.0, 1.0);
        let mut score = 0.72 * llm_conf + 0.28 * det_strength;
        if proposal.direction == "direct_request_to_me"
            && preq.source_kind != "email"
            && !preq.has_user_reference
            && !preq.has_self_commitment
        {
            score -= 0.12;
        }
        score.clamp(0.0, 0.99)
    } else {
        proposal.raw_confidence.clamp(0.0, 0.99)
    };

    if calibrated < min_confidence {
        return None;
    }

    let task_emb = embed_text_local_256(&clean_task);
    for existing in existing_open_task_texts {
        let ex_emb = embed_text_local_256(existing);
        if cosine_similarity(&task_emb, &ex_emb) >= 0.80 {
            return None;
        }
    }

    let now = Utc::now();
    let status = if auto_accept && calibrated >= 0.94 {
        "accepted".to_string()
    } else {
        "suggested".to_string()
    };
    let expires_at = if status == "suggested" {
        Some(now + Duration::days(7))
    } else {
        None
    };

    let fingerprint_hash = compute_task_fingerprint(
        &preq.source_kind,
        &preq.input.app_name,
        preq.input.browser_url.as_deref(),
        &preq.input.window_title,
        &clean_task,
    );

    let owner = if profile.display_name.trim().is_empty() {
        "Ich".to_string()
    } else {
        profile.display_name.clone()
    };

    let task = ContextTask {
        id: format!("ctx_task_{}", uuid::Uuid::new_v4().simple()),
        task: clean_task,
        owner,
        requester: proposal
            .requester
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        due_hint: proposal
            .due_hint
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        project_tag: proposal
            .project_tag
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .or_else(|| preq.input.project_tag.clone()),
        status,
        confidence: calibrated,
        direction: proposal.direction.clone(),
        extraction_mode: extraction_mode.to_string(),
        rationale: proposal.rationale.trim().to_string(),
        evidence_quote: proposal.evidence_quote.trim().to_string(),
        source_kind: preq.source_kind.clone(),
        source_app: preq.input.app_name.clone(),
        source_window_title: preq.input.window_title.clone(),
        source_url: preq.input.browser_url.clone(),
        source_snapshot_id: if preq.source_kind == "dictation" {
            None
        } else {
            Some(preq.input.id.clone())
        },
        source_episode_id: None,
        fingerprint_hash,
        notified_at: None,
        created_at: now,
        updated_at: now,
        expires_at,
        completed_at: None,
        completion_source: None,
        completion_evidence: None,
        completion_app: None,
        has_screenshot: false,
    };

    Some((task, task_emb))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OpenTaskRef {
    pub task_ref: String,
    pub task_text: String,
    pub owner: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCompletionProposal {
    pub task_ref: String,
    pub source_id: String,
    pub source_app: String,
    pub evidence_quote: String,
    pub confidence: f32,
    pub rationale: String,
}

fn completion_signal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(gesendet|verschickt|zugesandt|abgeschickt|geschickt|erledigt|abgeschlossen|fertiggestellt|fertig|angeh[aä]ngt|freigegeben|unterschrieben|unterzeichnet|[uü]berwiesen|merged|closed|resolved|fixed|deployed|submitted|completed|sent|attached|shipped|done)\b|ist\s+raus|wurde\s+(versandt|verschickt|gesendet|erledigt|abgeschlossen|freigegeben)|have\s+sent|just\s+sent|already\s+sent|is\s+done|has\s+been\s+(sent|merged|closed|completed|resolved)",
        )
        .expect("valid completion signal regex")
    })
}

fn completion_blocker_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(noch\s+nicht|nicht\s+(gesendet|verschickt|geschickt|erledigt|abgeschlossen|fertig|merged|closed)|werde\b|werden\s+wir|muss\s+noch|m[uü]ssen\s+noch|soll\s+noch|bitte\b|kannst\s+du|k[oö]nnen\s+sie|k[oö]nntest\s+du|not\s+yet|didn'?t|haven'?t|hasn'?t|won'?t|will\s+send|need\s+to|please\b|could\s+you|can\s+you|reminder)\b",
        )
        .expect("valid completion blocker regex")
    })
}

fn task_stopwords() -> &'static [&'static str] {
    &[
        "aber",
        "alle",
        "also",
        "auch",
        "beim",
        "bis",
        "bitte",
        "dann",
        "dass",
        "dein",
        "deine",
        "dem",
        "den",
        "der",
        "des",
        "die",
        "dies",
        "diese",
        "dieser",
        "doch",
        "durch",
        "eine",
        "einem",
        "einen",
        "einer",
        "eines",
        "euch",
        "für",
        "fuer",
        "gerade",
        "habe",
        "haben",
        "hat",
        "hier",
        "ich",
        "ihr",
        "ihre",
        "kann",
        "kein",
        "keine",
        "mal",
        "mein",
        "meine",
        "mich",
        "mir",
        "mit",
        "nach",
        "noch",
        "nur",
        "oder",
        "schon",
        "sehr",
        "sein",
        "seine",
        "sich",
        "sie",
        "sind",
        "soll",
        "über",
        "ueber",
        "und",
        "uns",
        "unter",
        "vom",
        "von",
        "vor",
        "was",
        "wenn",
        "wer",
        "wie",
        "wir",
        "wird",
        "wurde",
        "zum",
        "zur",
        "senden",
        "schicken",
        "verschicken",
        "erstellen",
        "prüfen",
        "pruefen",
        "machen",
        "fertig",
        "erledigen",
        "aktualisieren",
        "the",
        "and",
        "for",
        "with",
        "from",
        "that",
        "this",
        "have",
        "has",
        "had",
        "was",
        "were",
        "will",
        "just",
        "sent",
        "send",
        "done",
        "task",
        "update",
        "please",
        "about",
        "into",
        "your",
        "our",
        "all",
        "not",
        "yet",
        "now",
        "today",
        "heute",
        "morgen",
        "freitag",
        "montag",
        "dienstag",
        "mittwoch",
        "donnerstag",
        "samstag",
        "sonntag",
    ]
}

fn core_task_tokens(text: &str) -> Vec<String> {
    let stops = task_stopwords();
    let mut out: Vec<String> = normalize_for_grounding(text)
        .split_whitespace()
        .filter(|tok| tok.len() >= 4 && !stops.contains(tok))
        .map(|tok| tok.to_string())
        .collect();
    out.sort();
    out.dedup();
    out
}

/// Fast local check whether a snippet contains at least one non-negated completion indicator.
pub fn has_completion_signal(text: &str) -> bool {
    let cleaned = strip_email_quotes_and_signatures(text);
    if cleaned.trim().len() < 12 {
        return false;
    }
    completion_signal_re().is_match(&cleaned)
}

fn split_clauses(text: &str) -> Vec<&str> {
    text.split(['\n', '.', '!', ';'])
        .map(str::trim)
        .filter(|s| s.len() >= 10)
        .collect()
}

/// Deterministic offline matcher detecting clearly completed open tasks from context text.
/// Enforces high token overlap, explicit completion marker, and zero negation/future phrasing
/// within the same clause.
pub fn extract_offline_task_completions(
    input: &TaskSourceInput,
    open_tasks: &[OpenTaskRef],
    _profile: &UserProfile,
) -> Vec<TaskCompletionProposal> {
    if open_tasks.is_empty() {
        return Vec::new();
    }
    let cleaned = strip_email_quotes_and_signatures(&input.text);
    if !completion_signal_re().is_match(&cleaned) {
        return Vec::new();
    }

    let clauses = split_clauses(&cleaned);
    let mut matches: Vec<TaskCompletionProposal> = Vec::new();
    for clause in clauses {
        if clause.contains('?') {
            continue;
        }
        if !completion_signal_re().is_match(clause) || completion_blocker_re().is_match(clause) {
            continue;
        }
        let clause_norm = normalize_for_grounding(clause);
        for task in open_tasks {
            let t_tokens = core_task_tokens(&task.task_text);
            if t_tokens.is_empty() {
                continue;
            }
            let hits = t_tokens
                .iter()
                .filter(|tok| {
                    clause_norm.contains(tok.as_str())
                        || (tok.len() >= 6 && clause_norm.contains(&tok[..tok.len() - 2]))
                })
                .count();
            let coverage = (hits as f32) / (t_tokens.len() as f32);
            let strong_match = (hits >= 2 && coverage >= 0.55)
                || (t_tokens.len() == 1 && hits == 1 && t_tokens[0].len() >= 7);
            if !strong_match {
                continue;
            }
            let evidence: String = clause.chars().take(240).collect();
            if !is_evidence_grounded(&evidence, &cleaned) {
                continue;
            }
            let confidence = (0.86 + (coverage.min(1.0) * 0.10)).clamp(0.86, 0.96);
            if matches.iter().any(|m| m.task_ref == task.task_ref) {
                continue;
            }
            matches.push(TaskCompletionProposal {
                task_ref: task.task_ref.clone(),
                source_id: input.id.clone(),
                source_app: input.app_name.clone(),
                evidence_quote: evidence,
                confidence,
                rationale:
                    "Eindeutiges Abschluss-Signal im Kontext mit hoher Aufgaben-Übereinstimmung."
                        .to_string(),
            });
        }
    }
    matches
}

/// Validates any LLM- or rule-proposed task completion against grounding, negation, and threshold gates.
pub fn validate_task_completion_proposal(
    proposal: &TaskCompletionProposal,
    source_text: &str,
    valid_refs: &[OpenTaskRef],
    min_confidence: f32,
) -> Option<TaskCompletionProposal> {
    if proposal.confidence < min_confidence {
        return None;
    }
    if !valid_refs.iter().any(|t| t.task_ref == proposal.task_ref) {
        return None;
    }
    let cleaned = strip_email_quotes_and_signatures(source_text);
    let quote = proposal.evidence_quote.trim();
    if quote.len() < 8 || !is_evidence_grounded(quote, &cleaned) {
        return None;
    }
    if quote.contains('?') || completion_blocker_re().is_match(quote) {
        return None;
    }
    if !completion_signal_re().is_match(quote) {
        return None;
    }
    Some(TaskCompletionProposal {
        task_ref: proposal.task_ref.clone(),
        source_id: proposal.source_id.clone(),
        source_app: proposal.source_app.clone(),
        evidence_quote: quote.chars().take(320).collect(),
        confidence: proposal.confidence.clamp(0.0, 1.0),
        rationale: proposal.rationale.trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_profile() -> UserProfile {
        UserProfile {
            display_name: "Luka Asceric".to_string(),
            email: Some("luka@example.com".to_string()),
            ..Default::default()
        }
    }

    #[test]
    fn source_classifier_routes_mail_chat_issues_and_ignores_terminal() {
        assert_eq!(
            classify_task_source_kind("com.apple.Mail", "Mail", "Re: Vertrag", None),
            "email"
        );
        assert_eq!(
            classify_task_source_kind("com.tinyspeck.slackmacgap", "Slack", "#eng", None),
            "chat"
        );
        assert_eq!(
            classify_task_source_kind(
                "org.mozilla.firefox",
                "Firefox",
                "PR #42",
                Some("https://github.com/org/repo/pull/42")
            ),
            "issue"
        );
        assert_eq!(
            classify_task_source_kind("com.apple.Terminal", "Terminal", "cargo test", None),
            "other"
        );
    }

    #[test]
    fn quote_stripping_removes_quoted_replies_and_signatures() {
        let raw = "Hallo Luka,\nkannst du mir bitte das Angebot bis Freitag schicken?\n\nMit freundlichen Grüßen\nAnna\n\nOn Mon, Dec 14 wrote:\n> Kann Anna das erledigen?";
        let cleaned = strip_email_quotes_and_signatures(raw);
        assert!(cleaned.contains("das Angebot bis Freitag schicken"));
        assert!(!cleaned.contains("Mit freundlichen Grüßen"));
        assert!(!cleaned.contains("Kann Anna das erledigen"));
    }

    #[test]
    fn offline_extractor_captures_high_confidence_self_commitments_and_skips_completed() {
        let profile = test_profile();
        let allowed = vec![
            "email".to_string(),
            "chat".to_string(),
            "dictation".to_string(),
        ];

        let completed_input = TaskSourceInput {
            id: "snap_done".into(),
            source_kind_hint: None,
            app_bundle_id: "com.tinyspeck.slackmacgap".into(),
            app_name: "Slack".into(),
            window_title: "#ops".into(),
            browser_url: None,
            text: "Hey Luka, danke — den Bericht habe ich bereits geschickt, ist erledigt.".into(),
            dwell_ms: 14_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        if let Some(preq) = prequalify_context_for_tasks(&completed_input, &profile, &allowed) {
            assert!(extract_offline_high_confidence_tasks(&preq, &profile).is_empty());
        }

        let commit_input = TaskSourceInput {
            id: "dict_1".into(),
            source_kind_hint: Some("dictation".into()),
            app_bundle_id: String::new(),
            app_name: "Notizen".into(),
            window_title: "Diktat".into(),
            browser_url: None,
            text: "Erinnere mich daran, dass ich das AOK-Angebot bis Freitag prüfen und verschicken muss.".into(),
            dwell_ms: 0,
            captured_at: Utc::now(),
            project_tag: Some("AOK".into()),
        };
        let preq = prequalify_context_for_tasks(&commit_input, &profile, &allowed).unwrap();
        let raw = extract_offline_high_confidence_tasks(&preq, &profile);
        assert_eq!(raw.len(), 1);
        assert_eq!(raw[0].direction, "self_commitment");
        let calibrated = calibrate_and_validate_proposal(
            &raw[0],
            &preq,
            "offline_rule",
            &profile,
            &[],
            0.88,
            false,
        )
        .expect("dictation commitment should clear 0.88 threshold");
        assert!(calibrated.0.confidence >= 0.88);
        assert_eq!(calibrated.0.status, "suggested");
    }

    #[test]
    fn evidence_grounding_rejects_fabricated_quotes_and_respects_dedup() {
        let profile = test_profile();
        let allowed = vec!["email".to_string()];
        let input = TaskSourceInput {
            id: "snap_mail".into(),
            source_kind_hint: None,
            app_bundle_id: "com.apple.Mail".into(),
            app_name: "Mail".into(),
            window_title: "AOK Enterprise".into(),
            browser_url: None,
            text: "Hallo Luka, kannst du mir die Q4-Zahlen bitte bis morgen schicken?".into(),
            dwell_ms: 16_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        let preq = prequalify_context_for_tasks(&input, &profile, &allowed).unwrap();

        let hallucinated = RawTaskProposal {
            task: "Server-Migration durchführen".into(),
            direction: "direct_request_to_me".into(),
            evidence_quote: "Bitte migriere den Kubernetes-Cluster heute Nacht".into(),
            requester: Some("Anna".into()),
            due_hint: None,
            project_tag: None,
            raw_confidence: 0.96,
            rationale: "Fake quote".into(),
        };
        assert!(calibrate_and_validate_proposal(
            &hallucinated,
            &preq,
            "hybrid_llm",
            &profile,
            &[],
            0.88,
            true,
        )
        .is_none());

        let valid = RawTaskProposal {
            task: "Q4-Zahlen an Anna schicken".into(),
            direction: "direct_request_to_me".into(),
            evidence_quote: "kannst du mir die Q4-Zahlen bitte bis morgen schicken?".into(),
            requester: Some("Anna".into()),
            due_hint: Some("bis morgen".into()),
            project_tag: None,
            raw_confidence: 0.96,
            rationale: "Direkte Mail-Bitte mit Frist.".into(),
        };
        assert!(calibrate_and_validate_proposal(
            &valid,
            &preq,
            "hybrid_llm",
            &profile,
            &["Q4-Zahlen an Anna schicken".into()],
            0.88,
            false,
        )
        .is_none());
        let accepted =
            calibrate_and_validate_proposal(&valid, &preq, "hybrid_llm", &profile, &[], 0.88, true)
                .expect("grounded high confidence proposal passes");
        assert!(accepted.0.confidence >= 0.88);
    }

    #[test]
    fn formal_german_outlook_pwa_quote_request_clears_very_strict_with_or_without_name() {
        let profile = UserProfile {
            display_name: "Luka Asceric".to_string(),
            email: Some("luka.asceric@example.com".to_string()),
            ..Default::default()
        };
        let allowed = vec!["email".to_string(), "chat".to_string()];

        // 1. Surname greeting + Outlook PWA bundle ID + top Von/Gesendet header + formal German offer request
        let pwa_input = TaskSourceInput {
            id: "snap_outlook_pwa_1".into(),
            source_kind_hint: None,
            app_bundle_id: "com.microsoft.edgemac.app.eoficlgicibekocmfdomjbfnjmehnhcd".into(),
            app_name: "Outlook (PWA)".into(),
            window_title: "Outlook (PWA)".into(),
            browser_url: None,
            text: "Von: Max Mustermann <max@kunde.de> Gesendet: Montag, 14. Dezember 2026\nSehr geehrter Herr Asceric,\n\nwir wurden intern um die Zusendung eines Angebots für 50 Enterprise-Lizenzen gebeten. Bitte senden Sie uns das Angebot bis Freitag zu.\n\nMit freundlichen Grüßen\nMax Mustermann".into(),
            dwell_ms: 12_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        let preq = prequalify_context_for_tasks(&pwa_input, &profile, &allowed)
            .expect("Outlook PWA formal request must prequalify");
        assert!(preq.has_user_reference, "Surname Asceric must match");
        let raw = extract_offline_high_confidence_tasks(&preq, &profile);
        assert!(
            !raw.is_empty(),
            "Expected formal quote request task from Outlook PWA email"
        );
        let calibrated = calibrate_and_validate_proposal(
            &raw[0],
            &preq,
            "offline_rule",
            &profile,
            &[],
            0.88,
            false,
        )
        .expect("Formal German email request must clear very_strict 0.88");
        assert!(calibrated.0.confidence >= 0.88);

        // 2. Formal 1:1 email where greeting scrolled out of view + default user profile
        let anonymous_profile = UserProfile::default();
        let no_name_input = TaskSourceInput {
            id: "snap_outlook_pwa_2".into(),
            source_kind_hint: None,
            app_bundle_id: "com.microsoft.edgemac.app.eoficlgicibekocmfdomjbfnjmehnhcd".into(),
            app_name: "Outlook (PWA)".into(),
            window_title: "Outlook (PWA)".into(),
            browser_url: None,
            text: "Könnten Sie uns bitte ein aktualisiertes Angebot für das Q1-Projekt zukommen lassen? Vielen Dank vorab.".into(),
            dwell_ms: 12_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        let preq2 = prequalify_context_for_tasks(&no_name_input, &anonymous_profile, &allowed)
            .expect("Formal email request must prequalify even without user name in snippet");
        let raw2 = extract_offline_high_confidence_tasks(&preq2, &anonymous_profile);
        assert_eq!(raw2.len(), 1);
        let calibrated2 = calibrate_and_validate_proposal(
            &raw2[0],
            &preq2,
            "hybrid_llm",
            &anonymous_profile,
            &[],
            0.88,
            false,
        )
        .expect("1:1 email direct request clears very_strict even under hybrid_llm");
        assert!(calibrated2.0.confidence >= 0.88);

        // 3. Newsletter / completed email / third-party delegation stays rejected
        let newsletter = TaskSourceInput {
            id: "snap_newsletter".into(),
            source_kind_hint: None,
            app_bundle_id: "com.microsoft.edgemac.app.eoficlgicibekocmfdomjbfnjmehnhcd".into(),
            app_name: "Outlook (PWA)".into(),
            window_title: "Newsletter".into(),
            browser_url: None,
            text: "Hallo Herr Asceric, vielen Dank für die Rückmeldung — das Angebot haben wir bereits erhalten und abgeschlossen.".into(),
            dwell_ms: 16_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        if let Some(pq_news) = prequalify_context_for_tasks(&newsletter, &profile, &allowed) {
            assert!(extract_offline_high_confidence_tasks(&pq_news, &profile).is_empty());
        }

        let delegated = TaskSourceInput {
            id: "snap_delegated".into(),
            source_kind_hint: None,
            app_bundle_id: "com.apple.Mail".into(),
            app_name: "Mail".into(),
            window_title: "Team Sync".into(),
            browser_url: None,
            text: "@thomas Bitte senden Sie das Angebot bis Freitag an den Kunden.".into(),
            dwell_ms: 16_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        if let Some(pq_del) = prequalify_context_for_tasks(&delegated, &profile, &allowed) {
            assert!(extract_offline_high_confidence_tasks(&pq_del, &profile).is_empty());
        }
    }

    #[test]
    fn offline_completion_detector_matches_clear_completions_and_rejects_future_or_negated() {
        let profile = UserProfile {
            display_name: "Luka Asceric".into(),
            email: Some("luka@example.com".into()),
            ..Default::default()
        };
        let open_tasks = vec![
            OpenTaskRef {
                task_ref: "ctx:t1".into(),
                task_text: "Angebot für die Enterprise-Lizenzen an Max senden".into(),
                owner: "Luka Asceric".into(),
            },
            OpenTaskRef {
                task_ref: "mtg:m1:a1".into(),
                task_text: "Q4 Budget Forecast im Repository aktualisieren".into(),
                owner: "Luka Asceric".into(),
            },
        ];

        let sent_mail = TaskSourceInput {
            id: "snap_sent_1".into(),
            source_kind_hint: Some("email".into()),
            app_bundle_id: "com.microsoft.outlook".into(),
            app_name: "Outlook (PWA)".into(),
            window_title: "Gesendete Elemente — Enterprise-Lizenzen".into(),
            browser_url: None,
            text: "Hallo Max, ich habe das Angebot für die Enterprise-Lizenzen gerade verschickt. Viele Grüße, Luka".into(),
            dwell_ms: 8_000,
            captured_at: Utc::now(),
            project_tag: None,
        };
        assert!(has_completion_signal(&sent_mail.text));
        let matches = extract_offline_task_completions(&sent_mail, &open_tasks, &profile);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].task_ref, "ctx:t1");
        assert!(matches[0].confidence >= 0.90);

        let negated = TaskSourceInput {
            id: "snap_neg".into(),
            text: "Hallo Max, ich habe das Angebot für die Enterprise-Lizenzen noch nicht verschickt, kommt morgen.".into(),
            ..sent_mail.clone()
        };
        assert!(extract_offline_task_completions(&negated, &open_tasks, &profile).is_empty());

        let future_promise = TaskSourceInput {
            id: "snap_fut".into(),
            text: "Hallo Max, ich werde das Angebot für die Enterprise-Lizenzen morgen senden."
                .into(),
            ..sent_mail.clone()
        };
        assert!(
            extract_offline_task_completions(&future_promise, &open_tasks, &profile).is_empty()
        );
    }
}
