use crate::models::{DictationAppCategory, DictationReplacement, DictationStyle, VocabularyEntry};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

pub const MAX_VOCABULARY_ENTRIES: usize = 300;
pub const MIN_VOCABULARY_TERM_CHARS: usize = 2;
pub const MAX_VOCABULARY_TERM_CHARS: usize = 50;
pub const MAX_VOCABULARY_TERM_WORDS: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MisspellingApplyResult {
    pub text: String,
    pub matched_entry_ids: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ReplacementApplyResult {
    pub text: String,
    pub expanded_literals: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeterministicStyleOptions {
    pub style: DictationStyle,
    pub category: DictationAppCategory,
    pub is_single_line: bool,
    pub text_before_cursor: String,
    pub protected_terms: Vec<String>,
    pub strip_fillers: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutoAddCandidate {
    pub old_term: String,
    pub new_term: String,
    pub store_misspelling: bool,
}

// ---------------------------------------------------------------------------
// Validation & Normalization
// ---------------------------------------------------------------------------

fn collapse_whitespace(raw: &str) -> String {
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Validates and trims/normalizes a dictionary term or misspelling.
/// Rules: 2..=50 Unicode scalar values, 1..=6 whitespace-separated words.
pub fn validate_vocabulary_term(raw: &str) -> Result<String, String> {
    let clean = collapse_whitespace(raw);
    let char_count = clean.chars().count();
    if char_count < MIN_VOCABULARY_TERM_CHARS {
        return Err(format!(
            "Begriff muss mindestens {MIN_VOCABULARY_TERM_CHARS} Zeichen lang sein."
        ));
    }
    if char_count > MAX_VOCABULARY_TERM_CHARS {
        return Err(format!(
            "Begriff darf höchstens {MAX_VOCABULARY_TERM_CHARS} Zeichen lang sein."
        ));
    }
    let word_count = clean.split_whitespace().count();
    if word_count > MAX_VOCABULARY_TERM_WORDS {
        return Err(format!(
            "Begriff darf höchstens {MAX_VOCABULARY_TERM_WORDS} Wörter enthalten."
        ));
    }
    Ok(clean)
}

/// Validates, trims, and case-insensitively deduplicates misspelling patterns for `term`,
/// excluding `term` itself (case-insensitively) and invalid entries.
pub fn normalize_misspellings(term: &str, raw: &[String]) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    let canonical_lower = collapse_whitespace(term).to_lowercase();
    if !canonical_lower.is_empty() {
        seen.insert(canonical_lower);
    }

    let mut out = Vec::new();
    for item in raw {
        if let Ok(clean) = validate_vocabulary_term(item) {
            let lower = clean.to_lowercase();
            if seen.insert(lower) {
                out.push(clean);
            }
        }
    }
    out
}

/// Cleans and case-insensitively deduplicates spoken text replacements.
/// Drops entries with an empty trigger or empty replacement while preserving
/// multi-line formatting inside `replacement`.
pub fn normalize_replacements(raw: Vec<DictationReplacement>) -> Vec<DictationReplacement> {
    let mut seen: HashSet<String> = HashSet::new();
    let mut out = Vec::new();
    for item in raw {
        let trigger = collapse_whitespace(&item.trigger);
        let replacement = item.replacement.trim().to_string();
        if trigger.is_empty() || replacement.is_empty() {
            continue;
        }
        let key = trigger.to_lowercase();
        if !seen.insert(key) {
            continue;
        }
        let id = item.id.trim().to_string();
        let id = if id.is_empty() {
            format!("repl_{}", out.len() + 1)
        } else {
            id
        };
        out.push(DictationReplacement {
            id,
            trigger,
            replacement,
        });
    }
    out
}

// ---------------------------------------------------------------------------
// App Category Classification
// ---------------------------------------------------------------------------

fn parse_url_host_and_path(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_scheme = if let Some(idx) = trimmed.find("://") {
        &trimmed[idx + 3..]
    } else {
        trimmed
    };
    let authority_end = after_scheme
        .find(['/', '?', '#'])
        .unwrap_or(after_scheme.len());
    let authority = &after_scheme[..authority_end];
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port
        .split(':')
        .next()
        .unwrap_or("")
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty() || !host.contains('.') {
        return None;
    }

    let rest = &after_scheme[authority_end..];
    let path_end = rest.find(['?', '#']).unwrap_or(rest.len());
    let path = rest[..path_end].to_ascii_lowercase();
    Some((host, path))
}

/// Host of a browser URL for display, without path or query.
pub fn dictation_site_host(url: &str) -> Option<String> {
    parse_url_host_and_path(url)
        .map(|(host, _)| host.trim_start_matches("www.").to_string())
        .filter(|host| !host.is_empty())
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain
        || (host.len() > domain.len()
            && host.ends_with(domain)
            && host.as_bytes()[host.len() - domain.len() - 1] == b'.')
}

fn path_starts_with_segment(path: &str, segment: &str) -> bool {
    path == segment
        || path
            .strip_prefix(segment)
            .is_some_and(|rem| rem.starts_with('/'))
}

fn bundle_in(bundle: &str, known: &[&str]) -> bool {
    known.iter().any(|b| {
        bundle
            .strip_prefix(b)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

fn is_terminal_native(bundle: &str, app: &str) -> bool {
    bundle.starts_with("dev.warp.")
        || bundle_in(
            bundle,
            &[
                "com.apple.terminal",
                "com.googlecode.iterm2",
                "com.mitchellh.ghostty",
                "com.github.wez.wezterm",
                "org.alacritty",
                "io.alacritty",
                "net.kovidgoyal.kitty",
                "co.zeit.hyper",
            ],
        )
        || matches!(
            app,
            "terminal"
                | "iterm"
                | "iterm2"
                | "ghostty"
                | "warp"
                | "wezterm"
                | "alacritty"
                | "kitty"
                | "hyper"
        )
}

/// Terminal apps, where selected text is output and cannot be replaced. Code editors are not
/// included, and their integrated terminals cannot be told apart.
pub fn is_terminal_app(bundle_id: &str, app_name: &str) -> bool {
    is_terminal_native(
        &bundle_id.trim().to_ascii_lowercase(),
        &app_name.trim().to_ascii_lowercase(),
    )
}

fn is_code_terminal_native(bundle: &str, app: &str) -> bool {
    if is_terminal_native(bundle, app)
        || bundle.starts_with("com.jetbrains.")
        || bundle.starts_with("com.sublimetext.")
        || bundle.starts_with("dev.zed.zed")
    {
        return true;
    }

    let editor_bundles = [
        "com.microsoft.vscode",
        "com.microsoft.vscodeinsiders",
        "com.visualstudio.code",
        "com.vscodium",
        "com.todesktop.230313mzl4w4u92", // Cursor
        "com.exafunction.windsurf",
        "com.codeium.windsurf",
        "com.apple.dt.xcode",
        "com.google.android.studio",
        "com.panic.nova",
        "com.neovide.neovide",
    ];
    if bundle_in(bundle, &editor_bundles) {
        return true;
    }

    matches!(
        app,
        "code"
            | "code - insiders"
            | "visual studio code"
            | "vs code"
            | "vscodium"
            | "cursor"
            | "windsurf"
            | "zed"
            | "zed preview"
            | "xcode"
            | "nova"
            | "neovide"
            | "intellij idea"
            | "rustrover"
            | "pycharm"
            | "webstorm"
            | "goland"
            | "clion"
            | "phpstorm"
            | "rider"
            | "datagrip"
            | "rubymine"
            | "android studio"
    ) || app.starts_with("sublime text")
}

fn classify_browser_url(url: &str) -> Option<DictationAppCategory> {
    let (host, path) = parse_url_host_and_path(url)?;

    // 1. Code/IDE web environments (highest priority)
    const CODE_DOMAINS: &[&str] = &[
        "github.dev",
        "vscode.dev",
        "codesandbox.io",
        "stackblitz.com",
        "replit.com",
        "codepen.io",
    ];
    if CODE_DOMAINS.iter().any(|d| host_matches(&host, d)) {
        return Some(DictationAppCategory::CodeTerminal);
    }

    // 2. Work chat (check mail.google.com/chat before mail.google.com)
    if host == "mail.google.com" && path_starts_with_segment(&path, "/chat") {
        return Some(DictationAppCategory::WorkChat);
    }
    const WORK_CHAT_DOMAINS: &[&str] = &[
        "slack.com",
        "teams.microsoft.com",
        "teams.live.com",
        "chat.google.com",
        "app.element.io",
    ];
    if WORK_CHAT_DOMAINS.iter().any(|d| host_matches(&host, d)) {
        return Some(DictationAppCategory::WorkChat);
    }

    // 3. Email web apps
    const EMAIL_DOMAINS: &[&str] = &[
        "mail.google.com",
        "outlook.office.com",
        "outlook.office365.com",
        "outlook.live.com",
        "mail.superhuman.com",
        "mail.proton.me",
        "mail.protonmail.com",
        "app.fastmail.com",
        "www.fastmail.com",
        "mail.yahoo.com",
        "mail.icloud.com",
        "app.hey.com",
        "hey.com",
    ];
    if EMAIL_DOMAINS.iter().any(|d| host_matches(&host, d))
        || (host_matches(&host, "icloud.com") && path_starts_with_segment(&path, "/mail"))
    {
        return Some(DictationAppCategory::Email);
    }

    // 4. Personal chat web apps
    if host_matches(&host, "web.whatsapp.com")
        || host_matches(&host, "web.telegram.org")
        || host_matches(&host, "discord.com")
        || host_matches(&host, "messenger.com")
        || (host_matches(&host, "instagram.com") && path_starts_with_segment(&path, "/direct"))
        || ((host_matches(&host, "x.com") || host_matches(&host, "twitter.com"))
            && path_starts_with_segment(&path, "/messages"))
    {
        return Some(DictationAppCategory::PersonalChat);
    }

    None
}

/// Classifies the active target application into a dictation category.
/// Priority: Code/Terminal (native or web) > Browser URL > Native App > Other.
pub fn classify_dictation_app(
    bundle_id: &str,
    app_name: &str,
    browser_url: Option<&str>,
) -> DictationAppCategory {
    let bundle = bundle_id.trim().to_ascii_lowercase();
    let app = app_name.trim().to_ascii_lowercase();

    // 1. Native Code/Terminal apps always win
    if is_code_terminal_native(&bundle, &app) {
        return DictationAppCategory::CodeTerminal;
    }

    // 2. Browser URL classification (covers browsers + Chromium PWAs, including web IDEs)
    if let Some(url) = browser_url {
        if let Some(cat) = classify_browser_url(url) {
            return cat;
        }
    }

    // 3. Native Email apps
    if bundle == "com.apple.mail"
        || bundle == "com.microsoft.outlook"
        || bundle.contains("superhuman")
        || bundle.contains("readdle.smartemail")
        || bundle.contains("readdle.sparkdesktop")
        || bundle == "com.mimestream.mimestream"
        || bundle == "org.mozilla.thunderbird"
        || bundle.contains("airmail")
        || bundle.contains("canarymail")
        || bundle.contains("protonmail")
        || bundle.contains("proton.mail")
        || bundle == "com.freron.mailmate"
        || matches!(
            app.as_str(),
            "mail"
                | "apple mail"
                | "microsoft outlook"
                | "outlook"
                | "superhuman"
                | "spark"
                | "spark desktop"
                | "spark mail"
                | "mimestream"
                | "thunderbird"
                | "mailmate"
                | "proton mail"
                | "protonmail"
        )
        || app.contains("airmail")
        || app.contains("canary mail")
    {
        return DictationAppCategory::Email;
    }

    // 4. Native Work Chat apps
    if bundle == "com.tinyspeck.slackmacgap"
        || bundle.contains(".slack")
        || bundle.contains("microsoft.teams")
        || bundle.contains("webex")
        || bundle == "cisco-systems.spark"
        || bundle.contains("mattermost")
        || bundle == "im.riot.app"
        || bundle.contains("element.desktop")
        || bundle.contains("doist.twist")
        || bundle.contains("basecamp")
        || matches!(
            app.as_str(),
            "slack" | "teams" | "microsoft teams" | "mattermost" | "element" | "twist"
        )
        || app.starts_with("microsoft teams")
        || app.contains("webex")
        || app.contains("basecamp")
    {
        return DictationAppCategory::WorkChat;
    }

    // 5. Native Personal Chat apps
    if bundle == "com.apple.mobilesms"
        || bundle.contains("whatsapp")
        || bundle.contains("telegram")
        || bundle.contains("signal-desktop")
        || bundle == "org.whispersystems.signal"
        || bundle == "com.hnc.discord"
        || bundle.contains(".discord")
        || bundle == "com.facebook.archon"
        || bundle.starts_with("com.facebook.archon.")
        || bundle.contains("beeper")
        || bundle == "com.kishanbagaria.jack"
        || bundle == "com.texts.app"
        || matches!(
            app.as_str(),
            "messages" | "nachrichten" | "signal" | "messenger" | "texts"
        )
        || app.contains("whatsapp")
        || app.contains("telegram")
        || app.contains("discord")
        || app.contains("beeper")
    {
        return DictationAppCategory::PersonalChat;
    }

    DictationAppCategory::Other
}

// ---------------------------------------------------------------------------
// Smart Context Name & Jargon Hint Extraction
// ---------------------------------------------------------------------------

fn is_ui_chrome_word(lower: &str) -> bool {
    matches!(
        lower,
        "slack"
            | "chrome"
            | "google"
            | "safari"
            | "firefox"
            | "brave"
            | "edge"
            | "arc"
            | "vivaldi"
            | "opera"
            | "outlook"
            | "gmail"
            | "mail"
            | "teams"
            | "microsoft"
            | "whatsapp"
            | "telegram"
            | "signal"
            | "discord"
            | "messenger"
            | "messages"
            | "nachrichten"
            | "inbox"
            | "posteingang"
            | "drafts"
            | "entwürfe"
            | "sent"
            | "gesendet"
            | "archive"
            | "archiv"
            | "trash"
            | "papierkorb"
            | "spam"
            | "subject"
            | "betreff"
            | "reply"
            | "antworten"
            | "forward"
            | "weiterleiten"
            | "compose"
            | "verfassen"
            | "search"
            | "suche"
            | "suchen"
            | "settings"
            | "einstellungen"
            | "notifications"
            | "benachrichtigungen"
            | "unread"
            | "ungelesen"
            | "channels"
            | "kanäle"
            | "threads"
            | "direct"
            | "general"
            | "allgemein"
            | "untitled"
            | "unbenannt"
            | "window"
            | "fenster"
            | "document"
            | "dokument"
            | "secret"
            | "password"
            | "passwort"
            | "redacted"
            | "re"
            | "fw"
            | "fwd"
            | "aw"
            | "wg"
            | "cc"
            | "bcc"
            | "to"
            | "an"
            | "von"
            | "from"
            | "am"
            | "pm"
            | "ok"
            | "id"
            | "discussing"
            | "regarding"
            | "concerning"
            | "following"
            | "reviewing"
            | "updating"
            | "sharing"
            | "working"
            | "sending"
            | "checking"
            | "looking"
            | "waiting"
            | "attached"
            | "regards"
            | "cheers"
            | "greetings"
            | "grüße"
            | "liebe"
            | "lieber"
            | "geehrte"
            | "geehrter"
    )
}

fn looks_like_url(token: &str) -> bool {
    let low = token.to_ascii_lowercase();
    low.starts_with("http://")
        || low.starts_with("https://")
        || low.starts_with("www.")
        || (low.contains("://") && low.len() > 6)
}

fn is_camel_or_pascal_jargon(token: &str) -> bool {
    let chars: Vec<char> = token.chars().collect();
    if chars.len() < 3 {
        return false;
    }
    let has_lower = chars.iter().any(|c| c.is_lowercase());
    let has_internal_upper = chars.iter().skip(1).any(|c| c.is_uppercase());
    has_lower && has_internal_upper
}

fn is_all_caps_acronym(token: &str) -> bool {
    let letters: Vec<char> = token.chars().filter(|c| c.is_alphabetic()).collect();
    letters.len() >= 2
        && letters.len() <= 10
        && letters.iter().all(|c| c.is_uppercase())
        && token.chars().all(|c| c.is_alphanumeric() || c == '-')
}

fn is_title_word(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_uppercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    !rest.is_empty() && rest.iter().any(|c| c.is_lowercase())
}

fn strip_outer_punct(token: &str) -> &str {
    token.trim_matches(|c: char| {
        matches!(
            c,
            '.' | ','
                | '!'
                | '?'
                | ':'
                | ';'
                | '"'
                | '\''
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | '<'
                | '>'
                | '„'
                | '“'
                | '‚'
                | '‘'
                | '»'
                | '«'
                | '…'
                | '—'
                | '–'
                | '|'
                | '/'
                | '\\'
                | '#'
                | '*'
        )
    })
}

fn collect_hints_from_text(
    text: &str,
    max_terms: usize,
    seen: &mut HashSet<String>,
    covered_words: &mut HashSet<String>,
    out: &mut Vec<String>,
) {
    if out.len() >= max_terms || text.trim().is_empty() {
        return;
    }

    for segment in text.split(['\n', '\r', '|', '—', '–', '·', ';']) {
        if out.len() >= max_terms {
            break;
        }
        let raw_tokens: Vec<&str> = segment.split_whitespace().collect();
        let mut i = 0;
        while i < raw_tokens.len() && out.len() < max_terms {
            let raw = raw_tokens[i];
            if raw.contains("REDACTED")
                || raw.contains("***")
                || raw.contains('@')
                || looks_like_url(raw)
            {
                i += 1;
                continue;
            }
            let clean = strip_outer_punct(raw);
            if clean.chars().count() < MIN_VOCABULARY_TERM_CHARS
                || clean.chars().count() > 40
                || !clean.chars().any(|c| c.is_alphabetic())
            {
                i += 1;
                continue;
            }

            let lower = clean.to_lowercase();
            if is_ui_chrome_word(&lower) || is_common_stopword(&lower) {
                i += 1;
                continue;
            }

            // 1. Multi-word Title-Case proper names (e.g., "Siobhan Murphy")
            if is_title_word(clean) && !raw.ends_with(['.', ',', ':', '!', '?']) {
                let mut name_parts = vec![clean];
                let mut j = i + 1;
                while j < raw_tokens.len() && name_parts.len() < 3 {
                    let next_raw = raw_tokens[j];
                    if next_raw.contains('@')
                        || next_raw.contains("REDACTED")
                        || looks_like_url(next_raw)
                    {
                        break;
                    }
                    let next_clean = strip_outer_punct(next_raw);
                    let next_lower = next_clean.to_lowercase();
                    if next_clean.chars().count() >= 2
                        && is_title_word(next_clean)
                        && !is_ui_chrome_word(&next_lower)
                        && !is_common_stopword(&next_lower)
                    {
                        name_parts.push(next_clean);
                        j += 1;
                        if next_raw.ends_with(['.', ',', ':', '!', '?']) {
                            break;
                        }
                    } else {
                        break;
                    }
                }
                if name_parts.len() >= 2 {
                    let phrase = name_parts.join(" ");
                    let key = phrase.to_lowercase();
                    if seen.insert(key) {
                        for part in &name_parts {
                            covered_words.insert(part.to_lowercase());
                        }
                        out.push(phrase);
                    }
                    i = j;
                    continue;
                }
            }

            // 2. CamelCase / PascalCase jargon (e.g. "ScreenCaptureKit", "useState")
            if is_camel_or_pascal_jargon(clean) {
                if seen.insert(lower.clone()) {
                    covered_words.insert(lower);
                    out.push(clean.to_string());
                }
                i += 1;
                continue;
            }

            // 3. ALL-CAPS acronyms (e.g. "OKR", "MCP", "GDPR")
            if is_all_caps_acronym(clean) {
                if !clean.contains('_') && seen.insert(lower.clone()) {
                    covered_words.insert(lower);
                    out.push(clean.to_string());
                }
                i += 1;
                continue;
            }

            // 4. Standalone capitalized proper noun/jargon
            if is_title_word(clean) && !covered_words.contains(&lower) && seen.insert(lower.clone())
            {
                covered_words.insert(lower);
                out.push(clean.to_string());
            }

            i += 1;
        }
    }
}

/// Extracts up to `max_terms` proper names, technical identifiers, and acronyms from
/// the active window title and surrounding AX text snippet for STT vocabulary hinting.
pub fn extract_smart_context_name_hints(
    window_title: &str,
    snippet: &str,
    max_terms: usize,
) -> Vec<String> {
    if max_terms == 0 {
        return Vec::new();
    }
    let mut seen = HashSet::new();
    let mut covered_words = HashSet::new();
    let mut out = Vec::new();

    collect_hints_from_text(
        window_title,
        max_terms,
        &mut seen,
        &mut covered_words,
        &mut out,
    );
    collect_hints_from_text(snippet, max_terms, &mut seen, &mut covered_words, &mut out);
    out.truncate(max_terms);
    out
}

// ---------------------------------------------------------------------------
// Single-Pass Unicode-Boundary Misspellings & Replacements
// ---------------------------------------------------------------------------

struct SinglePassRule<'a> {
    pattern_key: String,
    pattern_len: usize,
    regex_fragment: String,
    replacement: &'a str,
    meta: &'a str,
}

fn build_regex_fragment(normalized_pattern: &str) -> String {
    normalized_pattern
        .split_whitespace()
        .map(regex::escape)
        .collect::<Vec<_>>()
        .join(r"\s+")
}

fn apply_single_pass_rules(
    text: &str,
    mut rules: Vec<SinglePassRule<'_>>,
) -> (String, Vec<String>) {
    if text.is_empty() || rules.is_empty() {
        return (text.to_string(), Vec::new());
    }

    // Deduplicate by lowercase normalized pattern (keep first), then sort longest-first.
    let mut deduped: Vec<SinglePassRule<'_>> = Vec::with_capacity(rules.len());
    let mut seen_keys: HashSet<String> = HashSet::new();
    for rule in rules.drain(..) {
        if seen_keys.insert(rule.pattern_key.clone()) {
            deduped.push(rule);
        }
    }
    deduped.sort_by_key(|a| std::cmp::Reverse(a.pattern_len));

    let mut lookup: HashMap<String, (&str, &str)> = HashMap::with_capacity(deduped.len());
    let mut fragments: Vec<String> = Vec::with_capacity(deduped.len());
    for rule in &deduped {
        lookup.insert(rule.pattern_key.clone(), (rule.replacement, rule.meta));
        fragments.push(rule.regex_fragment.clone());
    }

    let combined = format!(
        r"(?i)(?:^|[^\p{{L}}\p{{N}}_])(?P<m>(?:{}))(?:$|[^\p{{L}}\p{{N}}_])",
        fragments.join("|")
    );
    let Ok(re) = Regex::new(&combined) else {
        return (text.to_string(), Vec::new());
    };

    let mut out = String::with_capacity(text.len());
    let mut matched_meta: Vec<String> = Vec::new();
    let mut matched_set: HashSet<String> = HashSet::new();
    let mut emit_pos = 0usize;
    let mut search_pos = 0usize;

    while search_pos < text.len() {
        let Some(caps) = re.captures_at(text, search_pos) else {
            break;
        };
        let Some(m) = caps.name("m") else {
            break;
        };
        let key = collapse_whitespace(m.as_str()).to_lowercase();
        if let Some((replacement, meta)) = lookup.get(&key) {
            out.push_str(&text[emit_pos..m.start()]);
            out.push_str(replacement);
            if matched_set.insert((*meta).to_string()) {
                matched_meta.push((*meta).to_string());
            }
            emit_pos = m.end();
            search_pos = m.end();
        } else {
            // Defensive fallback: advance by one char to guarantee termination.
            let step = text[m.start()..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            search_pos = (m.start() + step).min(text.len());
        }
    }

    out.push_str(&text[emit_pos..]);
    (out, matched_meta)
}

/// Applies registered vocabulary misspellings in a single longest-first pass with
/// Unicode-aware word boundaries so replacements never recursively re-expand.
pub fn apply_vocabulary_misspellings(
    text: &str,
    vocab: &[VocabularyEntry],
) -> MisspellingApplyResult {
    let mut rules: Vec<SinglePassRule<'_>> = Vec::new();
    for entry in vocab {
        let term = entry.term.trim();
        if term.is_empty() {
            continue;
        }
        let term_lower = collapse_whitespace(term).to_lowercase();
        for miss in &entry.misspellings {
            let clean = collapse_whitespace(miss);
            if clean.is_empty() {
                continue;
            }
            let key = clean.to_lowercase();
            if key == term_lower {
                continue;
            }
            let pattern_len = clean.chars().count();
            let regex_fragment = build_regex_fragment(&clean);
            rules.push(SinglePassRule {
                pattern_key: key,
                pattern_len,
                regex_fragment,
                replacement: term,
                meta: entry.id.as_str(),
            });
        }
    }

    let (replaced, matched_entry_ids) = apply_single_pass_rules(text, rules);
    MisspellingApplyResult {
        text: replaced,
        matched_entry_ids,
    }
}

/// Applies spoken dictation text replacements in a single longest-first pass with
/// Unicode-aware word boundaries so expanded text is never re-expanded.
pub fn apply_dictation_replacements(
    text: &str,
    replacements: &[DictationReplacement],
) -> ReplacementApplyResult {
    let mut rules: Vec<SinglePassRule<'_>> = Vec::new();
    for item in replacements {
        let clean_trigger = collapse_whitespace(&item.trigger);
        let replacement = item.replacement.trim();
        if clean_trigger.is_empty() || replacement.is_empty() {
            continue;
        }
        let key = clean_trigger.to_lowercase();
        let pattern_len = clean_trigger.chars().count();
        let regex_fragment = build_regex_fragment(&clean_trigger);
        rules.push(SinglePassRule {
            pattern_key: key,
            pattern_len,
            regex_fragment,
            replacement,
            meta: replacement,
        });
    }

    let (replaced, expanded_literals) = apply_single_pass_rules(text, rules);
    ReplacementApplyResult {
        text: replaced,
        expanded_literals,
    }
}

// ---------------------------------------------------------------------------
// Deterministic Dictation Style Formatter
// ---------------------------------------------------------------------------

fn backtick_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"`[^`\n]+`").expect("valid backtick regex"))
}

fn url_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\b(?:https?://|www\.)[^\s<>()]+").expect("valid url regex"))
}

fn email_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"\b[A-Za-z0-9._%+\-]+@[A-Za-z0-9.\-]+\.[A-Za-z]{2,}\b")
            .expect("valid email regex")
    })
}

fn decimal_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"\b[vV]?\d+(?:\.\d+)+\b").expect("valid decimal regex"))
}

fn filler_standalone_re() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:^|[ \t\r\n])(?P<f>(?:(?:ähm|äh|öhm|öh|uhm|uh|erm)(?:,|\.\.\.)?|um(?:,|\.\.\.)))(?:$|[ \t\r\n])",
        )
        .expect("valid filler regex")
    })
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn trim_trailing_url_punct(slice: &str) -> usize {
    let mut end = slice.len();
    while end > 0 {
        let ch = slice[..end].chars().next_back().unwrap();
        if matches!(ch, '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}') {
            end -= ch.len_utf8();
        } else {
            break;
        }
    }
    end
}

fn find_protected_spans(text: &str, protected_terms: &[String]) -> Vec<(usize, usize)> {
    let mut spans: Vec<(usize, usize)> = Vec::new();

    // 1. Backtick code spans
    for m in backtick_re().find_iter(text) {
        spans.push((m.start(), m.end()));
    }

    // 2. URLs (strip trailing sentence punctuation so final period stays outside)
    for m in url_re().find_iter(text) {
        let trimmed_len = trim_trailing_url_punct(m.as_str());
        if trimmed_len > 0 {
            spans.push((m.start(), m.start() + trimmed_len));
        }
    }

    // 3. Email addresses
    for m in email_re().find_iter(text) {
        spans.push((m.start(), m.end()));
    }

    // 4. Decimal & version numbers (e.g. 3.5, 19.00, v1.9.14)
    for m in decimal_re().find_iter(text) {
        spans.push((m.start(), m.end()));
    }

    // 5. Explicit protected_terms (vocabulary terms & expanded replacement literals)
    let mut sorted_terms: Vec<&str> = protected_terms
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    sorted_terms.sort_by_key(|t| std::cmp::Reverse(t.chars().count()));
    sorted_terms.dedup();

    for term in sorted_terms {
        let first_is_word = term.chars().next().is_some_and(is_word_char);
        let last_is_word = term.chars().next_back().is_some_and(is_word_char);
        let mut search = 0usize;
        while search < text.len() {
            let Some(rel) = text[search..].find(term) else {
                break;
            };
            let start = search + rel;
            let end = start + term.len();
            let left_ok = !first_is_word
                || text[..start]
                    .chars()
                    .next_back()
                    .is_none_or(|c| !is_word_char(c));
            let right_ok =
                !last_is_word || text[end..].chars().next().is_none_or(|c| !is_word_char(c));
            if left_ok && right_ok {
                spans.push((start, end));
                search = end;
            } else {
                let step = text[start..]
                    .chars()
                    .next()
                    .map(|c| c.len_utf8())
                    .unwrap_or(1);
                search = (start + step).min(text.len());
            }
        }
    }

    // 6. Code identifiers: camelCase, PascalCase (2+ caps), snake_case, ALL-CAPS >= 2 letters
    let mut idx = 0usize;
    while idx < text.len() {
        let ch = text[idx..].chars().next().unwrap();
        if is_word_char(ch) {
            let start = idx;
            while idx < text.len() {
                let c = text[idx..].chars().next().unwrap();
                if is_word_char(c) {
                    idx += c.len_utf8();
                } else {
                    break;
                }
            }
            let token = &text[start..idx];
            let is_snake = token.contains('_') && token.chars().any(|c| c.is_alphanumeric());
            if is_snake || is_camel_or_pascal_jargon(token) || is_all_caps_acronym(token) {
                spans.push((start, idx));
            }
        } else {
            idx += ch.len_utf8();
        }
    }

    if spans.is_empty() {
        return spans;
    }

    // Sort and merge overlapping spans
    spans.sort_by_key(|&(s, e)| (s, e));
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(spans.len());
    for (s, e) in spans {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged.push((s, e));
    }
    merged
}

fn byte_in_spans(byte_idx: usize, spans: &[(usize, usize)]) -> bool {
    spans.iter().any(|&(s, e)| byte_idx >= s && byte_idx < e)
}

fn strip_spoken_fillers(text: &str, protected_terms: &[String]) -> String {
    let spans = find_protected_spans(text, protected_terms);
    let re = filler_standalone_re();
    let mut out = String::with_capacity(text.len());
    let mut emit_pos = 0usize;
    let mut search_pos = 0usize;

    while search_pos < text.len() {
        let Some(caps) = re.captures_at(text, search_pos) else {
            break;
        };
        let Some(m) = caps.name("f") else {
            break;
        };
        if spans.iter().any(|&(s, e)| m.start() < e && m.end() > s) {
            search_pos = m.end();
            continue;
        }
        out.push_str(&text[emit_pos..m.start()]);
        emit_pos = m.end();
        search_pos = m.end();
    }
    out.push_str(&text[emit_pos..]);

    // Clean horizontal spacing while preserving newlines
    let mut cleaned_lines: Vec<String> = Vec::new();
    for line in out.split('\n') {
        let mut s = line
            .split([' ', '\t'])
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        while s.starts_with(", ") {
            s = s[2..].trim_start().to_string();
        }
        cleaned_lines.push(s);
    }
    cleaned_lines.join("\n").trim().to_string()
}

fn capitalize_first_unprotected(text: &str, protected_terms: &[String]) -> String {
    let spans = find_protected_spans(text, protected_terms);
    if byte_in_spans(0, &spans) {
        return text.to_string();
    }
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if first.is_lowercase() {
        format!("{}{}", first.to_uppercase(), chars.as_str())
    } else {
        text.to_string()
    }
}

fn capitalize_sentence_starts(text: &str, protected_terms: &[String]) -> String {
    let spans = find_protected_spans(text, protected_terms);
    let mut out = String::with_capacity(text.len());
    let mut at_sentence_start = true;

    for (byte_idx, ch) in text.char_indices() {
        if byte_in_spans(byte_idx, &spans) {
            at_sentence_start = false;
            out.push(ch);
            continue;
        }
        if at_sentence_start && ch.is_alphabetic() {
            for upper in ch.to_uppercase() {
                out.push(upper);
            }
            at_sentence_start = false;
        } else {
            out.push(ch);
            if matches!(ch, '.' | '?' | '!' | '\n') {
                at_sentence_start = true;
            } else if !ch.is_whitespace()
                && !matches!(ch, '"' | '\'' | '(' | '[' | '„' | '“' | '«' | '-')
            {
                at_sentence_start = false;
            }
        }
    }
    out
}

fn count_sentences(text: &str, spans: &[(usize, usize)]) -> usize {
    let mut count = 0usize;
    let mut in_punct_run = false;
    for (byte_idx, ch) in text.char_indices() {
        if byte_in_spans(byte_idx, spans) {
            in_punct_run = false;
            continue;
        }
        if matches!(ch, '.' | '?' | '!') {
            if !in_punct_run {
                count += 1;
                in_punct_run = true;
            }
        } else {
            in_punct_run = false;
        }
    }
    count.max(usize::from(!text.trim().is_empty()))
}

fn strip_single_trailing_period(text: &str, protected_terms: &[String]) -> String {
    let trimmed = text.trim_end();
    if !trimmed.ends_with('.') || trimmed.ends_with("..") {
        return text.to_string();
    }
    let spans = find_protected_spans(trimmed, protected_terms);
    let dot_idx = trimmed.len() - 1;
    if byte_in_spans(dot_idx, &spans) {
        return text.to_string();
    }
    trimmed[..dot_idx].to_string()
}

fn apply_very_casual(text: &str, protected_terms: &[String]) -> String {
    let spans = find_protected_spans(text, protected_terms);
    let mut out = String::with_capacity(text.len());
    let chars: Vec<(usize, char)> = text.char_indices().collect();

    for (idx, &(byte_idx, ch)) in chars.iter().enumerate() {
        if byte_in_spans(byte_idx, &spans) {
            out.push(ch);
            continue;
        }
        if ch == '.' {
            let prev_alpha = idx > 0 && chars[idx - 1].1.is_alphabetic();
            let next_alpha = chars
                .get(idx + 1)
                .is_some_and(|&(_, next_ch)| next_ch.is_alphabetic());
            if prev_alpha && next_alpha {
                out.push(' ');
            }
            continue;
        }
        for low in ch.to_lowercase() {
            out.push(low);
        }
    }

    // Normalize horizontal spaces per line while preserving line breaks
    let mut lines: Vec<String> = Vec::new();
    for line in out.split('\n') {
        let collapsed = line
            .split([' ', '\t'])
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        lines.push(collapsed);
    }
    lines.join("\n").trim().to_string()
}

fn is_mid_sentence_before_cursor(text_before_cursor: &str) -> bool {
    if text_before_cursor.is_empty() || text_before_cursor.ends_with(['\n', '\r']) {
        return false;
    }
    let current_line = text_before_cursor
        .rsplit(['\n', '\r'])
        .next()
        .unwrap_or(text_before_cursor);
    let trimmed = current_line.trim_end_matches([' ', '\t']);
    let Some(last_ch) = trimmed.chars().next_back() else {
        return false;
    };
    last_ch.is_alphanumeric() || matches!(last_ch, ',' | ':' | ';' | '-' | '–' | '—')
}

/// Applies deterministic offline dictation styling, single-line normalization,
/// and mid-sentence cursor continuation while protecting URLs, emails, code identifiers,
/// decimals, and explicit vocabulary/replacement terms.
pub fn apply_deterministic_dictation_style(text: &str, opts: &DeterministicStyleOptions) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    // Code editors & terminals always preserve exact technical text unchanged.
    if opts.category == DictationAppCategory::CodeTerminal {
        return trimmed.to_string();
    }

    let mut out = if opts.strip_fillers {
        strip_spoken_fillers(trimmed, &opts.protected_terms)
    } else {
        trimmed.to_string()
    };
    if out.is_empty() {
        return String::new();
    }

    // Flatten newlines before applying style rules when targeting single-line fields.
    if opts.is_single_line {
        out = out
            .replace("\r\n", " ")
            .replace(['\r', '\n'], " ")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
    }

    match opts.style {
        DictationStyle::Auto => {
            out = capitalize_first_unprotected(&out, &opts.protected_terms);
        }
        DictationStyle::Formal => {
            out = capitalize_sentence_starts(&out, &opts.protected_terms);
            if let Some(last) = out.trim_end().chars().next_back() {
                if !matches!(last, '.' | '?' | '!' | ':' | ';' | ',') {
                    out = format!("{}.", out.trim_end());
                }
            }
        }
        DictationStyle::Casual => {
            out = capitalize_sentence_starts(&out, &opts.protected_terms);
            let spans = find_protected_spans(&out, &opts.protected_terms);
            let is_short = out.chars().count() <= 120
                && count_sentences(&out, &spans) <= 2
                && !out.contains("\n\n");
            if is_short {
                out = strip_single_trailing_period(&out, &opts.protected_terms);
            }
        }
        DictationStyle::VeryCasual => {
            out = apply_very_casual(&out, &opts.protected_terms);
        }
        DictationStyle::Excited => {
            out = capitalize_sentence_starts(&out, &opts.protected_terms);
            let trimmed_end = out.trim_end();
            if trimmed_end.ends_with('?') || trimmed_end.ends_with('!') {
                out = trimmed_end.to_string();
            } else if trimmed_end.ends_with('.') && !trimmed_end.ends_with("..") {
                let spans = find_protected_spans(trimmed_end, &opts.protected_terms);
                let dot_idx = trimmed_end.len() - 1;
                if !byte_in_spans(dot_idx, &spans) {
                    out = format!("{}!", &trimmed_end[..dot_idx]);
                }
            } else if trimmed_end
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric())
            {
                out = format!("{trimmed_end}!");
            }
        }
    }

    if opts.is_single_line {
        out = strip_single_trailing_period(&out, &opts.protected_terms);
    }

    // Cursor continuation: lowercase non-protected first word & prepend space if needed.
    if !out.is_empty() && is_mid_sentence_before_cursor(&opts.text_before_cursor) {
        let spans = find_protected_spans(&out, &opts.protected_terms);
        if !byte_in_spans(0, &spans) {
            let mut chars = out.chars();
            if let Some(first) = chars.next() {
                if first.is_uppercase() {
                    out = format!("{}{}", first.to_lowercase(), chars.as_str());
                }
            }
        }
        if !opts.text_before_cursor.ends_with([' ', '\t']) {
            out.insert(0, ' ');
        }
    }

    out
}

// ---------------------------------------------------------------------------
// Stopword Dictionary (DE + EN, strictly sorted for O(log N) binary_search)
// ---------------------------------------------------------------------------

const COMMON_STOPWORDS: &[&str] = &[
    "a",
    "ab",
    "aber",
    "about",
    "add",
    "after",
    "again",
    "against",
    "all",
    "alle",
    "allein",
    "allem",
    "allen",
    "aller",
    "alles",
    "already",
    "als",
    "also",
    "alt",
    "alte",
    "always",
    "am",
    "an",
    "and",
    "ander",
    "andere",
    "anderem",
    "anderen",
    "anderer",
    "anderes",
    "anfang",
    "anruf",
    "answer",
    "antwort",
    "any",
    "april",
    "arbeit",
    "are",
    "as",
    "ask",
    "at",
    "auch",
    "auf",
    "august",
    "aus",
    "back",
    "bad",
    "bauen",
    "be",
    "because",
    "been",
    "before",
    "begin",
    "bei",
    "beide",
    "beim",
    "being",
    "besser",
    "best",
    "better",
    "between",
    "big",
    "bild",
    "bin",
    "bis",
    "bist",
    "bitte",
    "bleiben",
    "block",
    "blocks",
    "both",
    "brief",
    "bring",
    "but",
    "by",
    "call",
    "can",
    "case",
    "change",
    "chat",
    "check",
    "close",
    "code",
    "come",
    "could",
    "da",
    "dabei",
    "dadurch",
    "dafür",
    "dagegen",
    "daher",
    "damit",
    "danach",
    "danke",
    "dann",
    "daran",
    "darauf",
    "daraus",
    "darf",
    "darin",
    "darum",
    "darüber",
    "das",
    "dass",
    "data",
    "datei",
    "daten",
    "davon",
    "davor",
    "day",
    "days",
    "dazu",
    "december",
    "dein",
    "deine",
    "deinem",
    "deinen",
    "deiner",
    "delete",
    "dem",
    "den",
    "denn",
    "der",
    "deren",
    "des",
    "deshalb",
    "dessen",
    "dezember",
    "dich",
    "did",
    "die",
    "dienstag",
    "dies",
    "diese",
    "dieselbe",
    "diesem",
    "diesen",
    "dieser",
    "dieses",
    "different",
    "ding",
    "dinge",
    "dir",
    "do",
    "doch",
    "does",
    "dokument",
    "done",
    "donnerstag",
    "dort",
    "down",
    "du",
    "durch",
    "dürfen",
    "each",
    "eben",
    "ein",
    "eine",
    "einem",
    "einen",
    "einer",
    "eines",
    "einfach",
    "einige",
    "einmal",
    "email",
    "ende",
    "er",
    "error",
    "erst",
    "erste",
    "es",
    "etwas",
    "euch",
    "euer",
    "eure",
    "even",
    "every",
    "fact",
    "fall",
    "februar",
    "february",
    "feel",
    "fehler",
    "feld",
    "fenster",
    "few",
    "file",
    "find",
    "finden",
    "fine",
    "first",
    "folder",
    "for",
    "frage",
    "freitag",
    "friday",
    "from",
    "früh",
    "für",
    "ganz",
    "gar",
    "geben",
    "gegen",
    "gehen",
    "geht",
    "geld",
    "genau",
    "gern",
    "gerne",
    "gestern",
    "get",
    "gibt",
    "give",
    "gleich",
    "go",
    "good",
    "great",
    "group",
    "groß",
    "große",
    "grund",
    "gruppe",
    "gut",
    "gute",
    "guten",
    "habe",
    "haben",
    "had",
    "hallo",
    "halt",
    "hand",
    "has",
    "hast",
    "hat",
    "hatte",
    "hatten",
    "haus",
    "have",
    "he",
    "help",
    "her",
    "here",
    "heute",
    "hey",
    "hi",
    "hier",
    "high",
    "hilfe",
    "him",
    "his",
    "hold",
    "home",
    "how",
    "i",
    "ich",
    "idea",
    "idee",
    "if",
    "ihm",
    "ihn",
    "ihnen",
    "ihr",
    "ihre",
    "ihrem",
    "ihren",
    "ihrer",
    "im",
    "immer",
    "in",
    "info",
    "into",
    "is",
    "issue",
    "ist",
    "it",
    "its",
    "ja",
    "jahr",
    "jahre",
    "januar",
    "january",
    "je",
    "jede",
    "jedem",
    "jeden",
    "jeder",
    "jedes",
    "jedoch",
    "jetzt",
    "juli",
    "july",
    "june",
    "juni",
    "just",
    "kann",
    "kannst",
    "karte",
    "keep",
    "kein",
    "keine",
    "keinem",
    "keinen",
    "keiner",
    "klar",
    "klein",
    "kleine",
    "know",
    "kommen",
    "kommt",
    "kopf",
    "kurz",
    "können",
    "könnte",
    "lang",
    "lange",
    "lassen",
    "last",
    "leave",
    "left",
    "less",
    "let",
    "leute",
    "life",
    "like",
    "line",
    "link",
    "list",
    "liste",
    "little",
    "live",
    "long",
    "look",
    "low",
    "lösung",
    "machen",
    "macht",
    "mai",
    "mail",
    "make",
    "mal",
    "man",
    "manche",
    "many",
    "march",
    "may",
    "me",
    "mean",
    "meeting",
    "mehr",
    "mein",
    "meine",
    "meinem",
    "meinen",
    "meiner",
    "mensch",
    "message",
    "mich",
    "might",
    "mir",
    "mit",
    "mittwoch",
    "monat",
    "monday",
    "montag",
    "month",
    "more",
    "morgen",
    "most",
    "move",
    "much",
    "muss",
    "musst",
    "must",
    "my",
    "märz",
    "müssen",
    "nach",
    "nachricht",
    "name",
    "need",
    "nehmen",
    "nein",
    "neu",
    "neue",
    "neuen",
    "neuer",
    "never",
    "new",
    "next",
    "nice",
    "nicht",
    "nichts",
    "nie",
    "no",
    "noch",
    "not",
    "note",
    "notes",
    "november",
    "now",
    "number",
    "nun",
    "nur",
    "nächste",
    "ob",
    "october",
    "oder",
    "of",
    "off",
    "oft",
    "ohne",
    "okay",
    "oktober",
    "old",
    "on",
    "one",
    "only",
    "open",
    "or",
    "ordner",
    "other",
    "our",
    "out",
    "over",
    "page",
    "part",
    "people",
    "person",
    "place",
    "plan",
    "platz",
    "play",
    "please",
    "point",
    "problem",
    "project",
    "projekt",
    "punkt",
    "put",
    "question",
    "read",
    "really",
    "recht",
    "remove",
    "right",
    "run",
    "sache",
    "sagen",
    "sagt",
    "same",
    "samstag",
    "saturday",
    "save",
    "say",
    "schlecht",
    "schlechte",
    "schon",
    "see",
    "seem",
    "sehen",
    "sehr",
    "sei",
    "sein",
    "seine",
    "seinem",
    "seinen",
    "seiner",
    "seit",
    "seite",
    "selbst",
    "send",
    "sent",
    "september",
    "she",
    "short",
    "should",
    "show",
    "sich",
    "sie",
    "sind",
    "small",
    "so",
    "sogar",
    "soll",
    "sollen",
    "sollte",
    "some",
    "sondern",
    "sonntag",
    "sonst",
    "sorry",
    "start",
    "still",
    "stop",
    "sunday",
    "super",
    "tag",
    "tage",
    "take",
    "talk",
    "task",
    "tasks",
    "team",
    "teil",
    "tell",
    "termin",
    "test",
    "text",
    "than",
    "thank",
    "thanks",
    "that",
    "the",
    "their",
    "them",
    "thema",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "things",
    "think",
    "this",
    "those",
    "thursday",
    "time",
    "to",
    "today",
    "toll",
    "tomorrow",
    "too",
    "try",
    "tuesday",
    "turn",
    "two",
    "um",
    "und",
    "uns",
    "unser",
    "unsere",
    "unter",
    "up",
    "update",
    "us",
    "use",
    "very",
    "viel",
    "viele",
    "vielen",
    "vielleicht",
    "vom",
    "von",
    "vor",
    "want",
    "war",
    "waren",
    "warum",
    "was",
    "way",
    "we",
    "wednesday",
    "week",
    "weg",
    "weil",
    "weiter",
    "welche",
    "welcher",
    "well",
    "welt",
    "wenig",
    "weniger",
    "wenn",
    "wer",
    "werde",
    "werden",
    "were",
    "what",
    "when",
    "where",
    "which",
    "while",
    "who",
    "why",
    "wie",
    "wieder",
    "will",
    "window",
    "wir",
    "wird",
    "wirklich",
    "wissen",
    "with",
    "wo",
    "woche",
    "wochen",
    "wohl",
    "wollen",
    "word",
    "words",
    "work",
    "world",
    "worse",
    "worst",
    "wort",
    "would",
    "write",
    "wurde",
    "wurden",
    "year",
    "yes",
    "yesterday",
    "yet",
    "you",
    "young",
    "your",
    "zeile",
    "zeit",
    "ziel",
    "zu",
    "zum",
    "zur",
    "zurück",
    "zusammen",
    "zwar",
    "zwischen",
    "über",
];

/// Returns true if `word` is a common German or English stopword / everyday word
/// that should not be auto-learned as vocabulary or stored as a global misspelling.
pub fn is_common_stopword(word: &str) -> bool {
    let cleaned = word
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    if cleaned.is_empty() {
        return false;
    }
    COMMON_STOPWORDS.binary_search(&cleaned.as_str()).is_ok()
}

// ---------------------------------------------------------------------------
// Auto-Add Spelling Correction Detector
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DiffToken {
    clean: String,
    preceded_by_sentence_end: bool,
}

fn tokenize_for_diff(text: &str) -> Vec<DiffToken> {
    let mut tokens = Vec::new();
    let mut prev_ended_sentence = true;

    for (line_idx, line) in text.split('\n').enumerate() {
        if line_idx > 0 {
            prev_ended_sentence = true;
        }
        for raw in line.split_whitespace() {
            let clean = strip_outer_punct(raw);
            if !clean.is_empty() {
                tokens.push(DiffToken {
                    clean: clean.to_string(),
                    preceded_by_sentence_end: prev_ended_sentence,
                });
            }
            prev_ended_sentence = raw.trim_end().ends_with(['.', '?', '!', ':']);
        }
    }
    tokens
}

fn next_char_boundary(text: &str, idx: usize) -> usize {
    if idx >= text.len() {
        return text.len();
    }
    idx + text[idx..]
        .chars()
        .next()
        .map(|c| c.len_utf8())
        .unwrap_or(1)
}

fn extract_anchored_span<'a>(
    pasted_text: &str,
    baseline_prefix: &str,
    baseline_suffix: &str,
    updated_field_text: &'a str,
) -> Option<&'a str> {
    if baseline_prefix.is_empty() && baseline_suffix.is_empty() {
        return Some(updated_field_text);
    }

    let target_len = pasted_text.len();

    if !baseline_prefix.is_empty() && !baseline_suffix.is_empty() {
        let mut best: Option<(usize, usize, usize)> = None;
        let mut search = 0usize;
        while let Some(rel) = updated_field_text[search..].find(baseline_prefix) {
            let prefix_start = search + rel;
            let start = prefix_start + baseline_prefix.len();
            let mut s_search = start;
            while let Some(s_rel) = updated_field_text[s_search..].find(baseline_suffix) {
                let end = s_search + s_rel;
                let dist = end.saturating_sub(start).abs_diff(target_len);
                if best.is_none_or(|(_, _, best_dist)| dist < best_dist) {
                    best = Some((start, end, dist));
                }
                let next_s = next_char_boundary(updated_field_text, end);
                if next_s <= s_search || next_s >= updated_field_text.len() {
                    break;
                }
                s_search = next_s;
            }
            let next_p = next_char_boundary(updated_field_text, prefix_start);
            if next_p <= search || next_p >= updated_field_text.len() {
                break;
            }
            search = next_p;
        }
        return best.map(|(s, e, _)| &updated_field_text[s..e]);
    }

    if !baseline_prefix.is_empty() {
        let mut best: Option<(usize, usize)> = None;
        let mut search = 0usize;
        while let Some(rel) = updated_field_text[search..].find(baseline_prefix) {
            let prefix_start = search + rel;
            let start = prefix_start + baseline_prefix.len();
            let dist = updated_field_text
                .len()
                .saturating_sub(start)
                .abs_diff(target_len);
            if best.is_none_or(|(_, best_dist)| dist < best_dist) {
                best = Some((start, dist));
            }
            let next_p = next_char_boundary(updated_field_text, prefix_start);
            if next_p <= search || next_p >= updated_field_text.len() {
                break;
            }
            search = next_p;
        }
        return best.map(|(s, _)| &updated_field_text[s..]);
    }

    // Only baseline_suffix is non-empty
    let mut best: Option<(usize, usize)> = None;
    let mut search = 0usize;
    while let Some(rel) = updated_field_text[search..].find(baseline_suffix) {
        let end = search + rel;
        let dist = end.abs_diff(target_len);
        if best.is_none_or(|(_, best_dist)| dist < best_dist) {
            best = Some((end, dist));
        }
        let next_s = next_char_boundary(updated_field_text, end);
        if next_s <= search || next_s >= updated_field_text.len() {
            break;
        }
        search = next_s;
    }
    best.map(|(e, _)| &updated_field_text[..e])
}

fn levenshtein_distance(a: &str, b: &str) -> usize {
    let a_chars: Vec<char> = a.chars().collect();
    let b_chars: Vec<char> = b.chars().collect();
    let m = a_chars.len();
    let n = b_chars.len();
    if m == 0 {
        return n;
    }
    if n == 0 {
        return m;
    }

    let mut prev: Vec<usize> = (0..=n).collect();
    let mut curr: Vec<usize> = vec![0; n + 1];

    for (i, &ca) in a_chars.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[n]
}

fn normalized_levenshtein(a: &str, b: &str) -> f32 {
    let max_len = a.chars().count().max(b.chars().count());
    if max_len == 0 {
        return 1.0;
    }
    let dist = levenshtein_distance(a, b);
    1.0 - (dist as f32 / max_len as f32)
}

fn is_vowel(c: char) -> bool {
    matches!(c, 'a' | 'e' | 'i' | 'o' | 'u' | 'ä' | 'ö' | 'ü' | 'y')
}

fn strict_consonant_skeleton(s: &str) -> String {
    let mut out = String::new();
    let mut last: Option<char> = None;
    for ch in s.to_lowercase().chars() {
        if !ch.is_alphabetic() || is_vowel(ch) {
            continue;
        }
        if last != Some(ch) {
            out.push(ch);
            last = Some(ch);
        }
    }
    out
}

fn phonetic_consonant_skeleton(s: &str) -> String {
    let letters: String = s
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphabetic())
        .collect();
    let normalized = letters
        .replace("sch", "s")
        .replace("sh", "s")
        .replace("bh", "v")
        .replace("ph", "f")
        .replace("ck", "k")
        .replace("ch", "k")
        .replace("th", "t")
        .replace("dt", "t")
        .replace("qu", "k")
        .replace('ß', "s");

    let mut out = String::new();
    let mut last: Option<char> = None;
    for ch in normalized.chars() {
        if is_vowel(ch) || ch == 'h' {
            continue;
        }
        let mapped = match ch {
            'c' | 'q' => 'k',
            other => other,
        };
        if last != Some(mapped) {
            out.push(mapped);
            last = Some(mapped);
        }
    }
    out
}

fn shares_consonant_skeleton(old_term: &str, new_term: &str) -> bool {
    let strict_old = strict_consonant_skeleton(old_term);
    let strict_new = strict_consonant_skeleton(new_term);
    if strict_old.chars().count() >= 3 && strict_old == strict_new {
        return true;
    }

    let phon_old = phonetic_consonant_skeleton(old_term);
    let phon_new = phonetic_consonant_skeleton(new_term);
    phon_old.chars().count() >= 3 && phon_old == phon_new
}

fn has_proper_noun_or_jargon_signature(new_term: &str, new_hunk: &[DiffToken]) -> bool {
    let is_hyphenated = new_term.contains('-')
        && new_term
            .split('-')
            .all(|part| part.chars().any(|c| c.is_alphanumeric()));
    let is_capitalized_mid_sentence = new_hunk.first().is_some_and(|tok| {
        !tok.preceded_by_sentence_end && tok.clean.chars().next().is_some_and(|c| c.is_uppercase())
    });
    is_camel_or_pascal_jargon(new_term)
        || is_all_caps_acronym(new_term)
        || is_hyphenated
        || is_capitalized_mid_sentence
}

/// Conservatively detects a single-hunk spelling/name/jargon correction applied by the user
/// right after dictation paste.
///
/// Pre-flight contract for `existing_terms` and `suppressed_terms`:
/// - Always returns `None` if `new_term` (case-insensitive) is in `suppressed_terms`.
/// - Returns `None` if `new_term` (case-insensitive) is in `existing_terms` AND `!store_misspelling`.
/// - Returns `Some(AutoAddCandidate)` when `new_term` IS in `existing_terms` AND `store_misspelling`
///   is `true`, so callers can attach a novel misspelling to the existing entry without duplicating it.
pub fn detect_auto_add_spelling_correction(
    pasted_text: &str,
    baseline_prefix: &str,
    baseline_suffix: &str,
    updated_field_text: &str,
    existing_terms: &[String],
    suppressed_terms: &[String],
) -> Option<AutoAddCandidate> {
    if pasted_text.trim().is_empty() || updated_field_text.trim().is_empty() {
        return None;
    }

    let current_span = extract_anchored_span(
        pasted_text,
        baseline_prefix,
        baseline_suffix,
        updated_field_text,
    )?;

    if current_span.trim() == pasted_text.trim() {
        return None;
    }

    let old_tokens = tokenize_for_diff(pasted_text);
    let new_tokens = tokenize_for_diff(current_span);
    if old_tokens.is_empty() || new_tokens.is_empty() {
        return None;
    }

    // Longest common prefix (case-sensitive so capitalization fixes are detectable)
    let mut prefix_len = 0usize;
    while prefix_len < old_tokens.len()
        && prefix_len < new_tokens.len()
        && old_tokens[prefix_len].clean == new_tokens[prefix_len].clean
    {
        prefix_len += 1;
    }

    // Longest common suffix within remaining tokens
    let mut suffix_len = 0usize;
    while suffix_len < (old_tokens.len() - prefix_len)
        && suffix_len < (new_tokens.len() - prefix_len)
        && old_tokens[old_tokens.len() - 1 - suffix_len].clean
            == new_tokens[new_tokens.len() - 1 - suffix_len].clean
    {
        suffix_len += 1;
    }

    let old_hunk = &old_tokens[prefix_len..old_tokens.len() - suffix_len];
    let new_hunk = &new_tokens[prefix_len..new_tokens.len() - suffix_len];

    // Require exactly one contiguous replacement hunk of 1..=2 old words -> 1..=2 new words.
    if !(1..=2).contains(&old_hunk.len()) || !(1..=2).contains(&new_hunk.len()) {
        return None;
    }

    // Enforce 35% cap for dictations with >= 6 words (exempt 1..=5-word dictations).
    let total_words = old_tokens.len();
    let changed_words = old_hunk.len().max(new_hunk.len());
    if total_words >= 6 && changed_words * 100 > total_words * 35 {
        return None;
    }

    let old_term = old_hunk
        .iter()
        .map(|t| t.clean.as_str())
        .collect::<Vec<_>>()
        .join(" ");
    let new_term = new_hunk
        .iter()
        .map(|t| t.clean.as_str())
        .collect::<Vec<_>>()
        .join(" ");

    // Validate new_term for dictionary storage
    let new_term = validate_vocabulary_term(&new_term).ok()?;
    if new_term.split_whitespace().count() > 3
        || !new_term.chars().any(|c| c.is_alphabetic())
        || looks_like_url(&new_term)
        || new_term.contains('@')
    {
        return None;
    }

    // Reject stopwords / common everyday words
    if is_common_stopword(&new_term) || new_term.split_whitespace().all(is_common_stopword) {
        return None;
    }

    // Decide whether old_term is safe to store as a deterministic misspelling
    let store_misspelling = validate_vocabulary_term(&old_term).is_ok()
        && !old_term.split_whitespace().all(is_common_stopword)
        && old_term.to_lowercase() != new_term.to_lowercase();

    // Respect suppressed_terms unconditionally, and existing_terms when no misspelling can be attached
    let new_lower = new_term.to_lowercase();
    if suppressed_terms
        .iter()
        .any(|s| collapse_whitespace(s).to_lowercase() == new_lower)
    {
        return None;
    }
    let already_exists = existing_terms
        .iter()
        .any(|e| collapse_whitespace(e).to_lowercase() == new_lower);
    if already_exists && !store_misspelling {
        return None;
    }

    // Similarity / phonetic skeleton / proper-noun-jargon gate
    let old_lower = old_term.to_lowercase();
    let old_compact: String = old_lower.chars().filter(|c| !c.is_whitespace()).collect();
    let new_compact: String = new_lower.chars().filter(|c| !c.is_whitespace()).collect();
    let sim = normalized_levenshtein(&old_lower, &new_lower)
        .max(normalized_levenshtein(&old_compact, &new_compact));

    let passes_similarity = sim >= 0.45
        || shares_consonant_skeleton(&old_term, &new_term)
        || (has_proper_noun_or_jargon_signature(&new_term, new_hunk) && sim >= 0.35);

    if !passes_similarity {
        return None;
    }

    Some(AutoAddCandidate {
        old_term,
        new_term,
        store_misspelling,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::BacktextEvent;
    use crate::models::{AiProviderSettings, DictationAppStyles};
    use chrono::Utc;

    fn make_vocab(id: &str, term: &str, misspellings: &[&str]) -> VocabularyEntry {
        VocabularyEntry {
            id: id.into(),
            term: term.into(),
            phonetic_hint: None,
            category: "Fachbegriff".into(),
            project_tag: None,
            misspellings: misspellings.iter().map(|s| (*s).to_string()).collect(),
            source: "manual".into(),
            use_count: 0,
            last_used_at: None,
            created_at: Utc::now(),
        }
    }

    #[test]
    fn common_stopwords_table_is_strictly_sorted_and_covers_de_and_en() {
        for pair in COMMON_STOPWORDS.windows(2) {
            assert!(
                pair[0] < pair[1],
                "COMMON_STOPWORDS out of order or duplicate: '{}' vs '{}'",
                pair[0],
                pair[1]
            );
        }
        assert!(is_common_stopword("block"));
        assert!(is_common_stopword("Block."));
        assert!(is_common_stopword("schlecht"));
        assert!(is_common_stopword("Monday"));
        assert!(!is_common_stopword("Kubernetes"));
        assert!(!is_common_stopword("Siobhan"));
        assert!(!is_common_stopword("Tekto"));
        assert!(!is_common_stopword(""));
    }

    #[test]
    fn models_and_events_deserialize_with_backward_compatible_defaults() {
        let legacy_vocab_json = r#"{
            "id": "voc_1",
            "term": "Kubernetes",
            "phonetic_hint": null,
            "category": "Tech",
            "project_tag": null,
            "created_at": "2026-12-30T10:00:00Z"
        }"#;
        let vocab: VocabularyEntry = serde_json::from_str(legacy_vocab_json).unwrap();
        assert!(vocab.misspellings.is_empty());
        assert_eq!(vocab.source, "manual");
        assert_eq!(vocab.use_count, 0);
        assert!(vocab.last_used_at.is_none());

        let defaults = AiProviderSettings::default();
        assert!(defaults.voice_typing_smart_context);
        assert!(defaults.voice_typing_auto_add_words);
        assert!(defaults.voice_typing_edit_selection);
        let mut legacy = serde_json::to_value(&defaults).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("voice_typing_edit_selection");
        let legacy: AiProviderSettings = serde_json::from_value(legacy).unwrap();
        assert!(legacy.voice_typing_edit_selection);
        let info = serde_json::to_value(crate::DictationContextInfo::default()).unwrap();
        assert!(info.get("edited_selection").is_none());
        assert_eq!(
            defaults.voice_typing_app_styles,
            DictationAppStyles::default()
        );
        assert!(defaults.voice_typing_replacements.is_empty());

        let ev = BacktextEvent::DictationWordAutoAdded {
            entry_id: "voc_auto".into(),
            term: "Siobhan".into(),
            replaced_from: Some("Shavon".into()),
            added_misspelling_only: None,
            anchor: None,
        };
        let val = serde_json::to_value(&ev).unwrap();
        assert_eq!(val["event"], "dictation_word_auto_added");
        assert_eq!(val["payload"]["term"], "Siobhan");
        assert_eq!(val["payload"]["replaced_from"], "Shavon");
    }

    #[test]
    fn validate_vocabulary_term_and_normalizers_enforce_limits() {
        assert_eq!(
            validate_vocabulary_term("  Kubernetes  ").unwrap(),
            "Kubernetes"
        );
        assert_eq!(validate_vocabulary_term("ÄÖ").unwrap(), "ÄÖ");
        assert!(validate_vocabulary_term("a").is_err());
        assert!(validate_vocabulary_term("   ").is_err());
        assert!(validate_vocabulary_term(&"ä".repeat(50)).is_ok());
        assert!(validate_vocabulary_term(&"ä".repeat(51)).is_err());
        assert!(validate_vocabulary_term("one two three four five six").is_ok());
        assert!(validate_vocabulary_term("one two three four five six seven").is_err());

        let normalized = normalize_misspellings(
            "Tekto",
            &[
                "tekto".into(),
                "  tech toe ".into(),
                "TECH TOE".into(),
                "x".into(),
                "tecto".into(),
            ],
        );
        assert_eq!(normalized, vec!["tech toe", "tecto"]);

        let repls = normalize_replacements(vec![
            DictationReplacement {
                id: "1".into(),
                trigger: "  my email  ".into(),
                replacement: "luka@example.com".into(),
            },
            DictationReplacement {
                id: "2".into(),
                trigger: "MY EMAIL".into(),
                replacement: "duplicate@example.com".into(),
            },
            DictationReplacement {
                id: "3".into(),
                trigger: "   ".into(),
                replacement: "ignored".into(),
            },
            DictationReplacement {
                id: "4".into(),
                trigger: "signature".into(),
                replacement: "Best,\nLuka".into(),
            },
        ]);
        assert_eq!(repls.len(), 2);
        assert_eq!(repls[0].trigger, "my email");
        assert_eq!(repls[0].replacement, "luka@example.com");
        assert_eq!(repls[1].trigger, "signature");
        assert_eq!(repls[1].replacement, "Best,\nLuka");
    }

    #[test]
    fn classify_dictation_app_prioritizes_code_then_browser_url_then_native() {
        assert_eq!(
            classify_dictation_app("com.microsoft.VSCode", "Code", None),
            DictationAppCategory::CodeTerminal
        );
        assert_eq!(
            classify_dictation_app(
                "com.google.Chrome",
                "Google Chrome",
                Some("https://github.dev/org/repo")
            ),
            DictationAppCategory::CodeTerminal
        );
        assert_eq!(
            classify_dictation_app(
                "com.google.Chrome",
                "Google Chrome",
                Some("https://mail.google.com/mail/u/0/#inbox")
            ),
            DictationAppCategory::Email
        );
        assert_eq!(
            classify_dictation_app(
                "com.google.Chrome",
                "Google Chrome",
                Some("https://mail.google.com/chat/u/0/")
            ),
            DictationAppCategory::WorkChat
        );
        assert_eq!(
            classify_dictation_app(
                "com.apple.Safari",
                "Safari",
                Some("https://app.slack.com/client/T1/C1")
            ),
            DictationAppCategory::WorkChat
        );
        assert_eq!(
            classify_dictation_app(
                "com.google.Chrome",
                "Google Chrome",
                Some("https://web.whatsapp.com/")
            ),
            DictationAppCategory::PersonalChat
        );
        assert_eq!(
            classify_dictation_app("com.apple.mail", "Mail", None),
            DictationAppCategory::Email
        );
        assert_eq!(
            classify_dictation_app("com.tinyspeck.slackmacgap", "Slack", None),
            DictationAppCategory::WorkChat
        );
        assert_eq!(
            classify_dictation_app("org.whispersystems.signal-desktop", "Signal", None),
            DictationAppCategory::PersonalChat
        );
        assert_eq!(
            classify_dictation_app("com.openai.chat", "ChatGPT", None),
            DictationAppCategory::Other
        );
        // Host suffix spoofing must not match
        assert_eq!(
            classify_dictation_app(
                "com.google.Chrome",
                "Google Chrome",
                Some("https://evil-slack.com/app")
            ),
            DictationAppCategory::Other
        );
        // German macOS Messages app name & JetBrains IDE
        assert_eq!(
            classify_dictation_app("", "Nachrichten", None),
            DictationAppCategory::PersonalChat
        );
        assert_eq!(
            classify_dictation_app("com.jetbrains.rustrover", "RustRover", None),
            DictationAppCategory::CodeTerminal
        );
    }

    #[test]
    fn misspellings_and_replacements_longest_first_unicode_no_double_expansion() {
        let vocab = vec![
            make_vocab("v_tekto", "Tekto", &["tech toe", "tech"]),
            make_vocab("v_buero", "Büro", &["buero"]),
            make_vocab("v_uebung", "Übung", &["uebung"]),
        ];
        let res = apply_vocabulary_misspellings("Wir nutzen tech toe im buero", &vocab);
        assert_eq!(res.text, "Wir nutzen Tekto im Büro");
        assert_eq!(res.matched_entry_ids.len(), 2);
        assert!(res.matched_entry_ids.contains(&"v_tekto".to_string()));
        assert!(res.matched_entry_ids.contains(&"v_buero".to_string()));

        // Adjacent matches separated by a single space and Unicode word-boundary protection
        let adj =
            apply_vocabulary_misspellings("buero uebung grossbuero technology tech toes", &vocab);
        assert_eq!(adj.text, "Büro Übung grossbuero technology Tekto toes");

        // Non-recursive replacements & longest-first trigger matching
        let repls = vec![
            DictationReplacement {
                id: "1".into(),
                trigger: "my email".into(),
                replacement: "luka@example.com".into(),
            },
            DictationReplacement {
                id: "2".into(),
                trigger: "email".into(),
                replacement: "WRONG".into(),
            },
            DictationReplacement {
                id: "3".into(),
                trigger: "chain a".into(),
                replacement: "chain b".into(),
            },
            DictationReplacement {
                id: "4".into(),
                trigger: "chain b".into(),
                replacement: "SHOULD_NOT_EXPAND".into(),
            },
        ];
        let r = apply_dictation_replacements("Send it to my email please", &repls);
        assert_eq!(r.text, "Send it to luka@example.com please");
        assert_eq!(r.expanded_literals, vec!["luka@example.com"]);

        let non_rec = apply_dictation_replacements("Use chain a now", &repls);
        assert_eq!(non_rec.text, "Use chain b now");
        assert_eq!(non_rec.expanded_literals, vec!["chain b"]);
    }

    #[test]
    fn deterministic_styles_preserve_code_urls_decimals_and_handle_single_line_and_cursor() {
        // VeryCasual lowercases prose, drops prose periods, keeps '?' + '3.5' + URL + 'Kubernetes' + email
        let vc = apply_deterministic_dictation_style(
            "Wir nutzen Kubernetes 3.5. Mehr unter https://docs.k8s.io/v1.2. Mail an luka@example.com. Klappt das?",
            &DeterministicStyleOptions {
                style: DictationStyle::VeryCasual,
                category: DictationAppCategory::PersonalChat,
                protected_terms: vec!["Kubernetes".into(), "luka@example.com".into()],
                ..Default::default()
            },
        );
        assert_eq!(
            vc,
            "wir nutzen Kubernetes 3.5 mehr unter https://docs.k8s.io/v1.2 mail an luka@example.com klappt das?"
        );

        // VeryCasual preserves camelCase, PascalCase, snake_case, ALL-CAPS, and backtick code
        let vc_code = apply_deterministic_dictation_style(
            "Check useState, ScreenCaptureKit, voice_style, API und `my.code()`. Ok?",
            &DeterministicStyleOptions {
                style: DictationStyle::VeryCasual,
                category: DictationAppCategory::PersonalChat,
                ..Default::default()
            },
        );
        assert_eq!(
            vc_code,
            "check useState, ScreenCaptureKit, voice_style, API und `my.code()` ok?"
        );

        // Casual drops trailing '.' on short message, keeps '?' and keeps '.' on > 2 sentences
        let casual_short = apply_deterministic_dictation_style(
            "bin gleich da.",
            &DeterministicStyleOptions {
                style: DictationStyle::Casual,
                category: DictationAppCategory::WorkChat,
                ..Default::default()
            },
        );
        assert_eq!(casual_short, "Bin gleich da");

        let casual_q = apply_deterministic_dictation_style(
            "bist du schon da?",
            &DeterministicStyleOptions {
                style: DictationStyle::Casual,
                category: DictationAppCategory::WorkChat,
                ..Default::default()
            },
        );
        assert_eq!(casual_q, "Bist du schon da?");

        let casual_long = apply_deterministic_dictation_style(
            "erster satz. zweiter satz. dritter satz.",
            &DeterministicStyleOptions {
                style: DictationStyle::Casual,
                category: DictationAppCategory::WorkChat,
                ..Default::default()
            },
        );
        assert_eq!(casual_long, "Erster satz. Zweiter satz. Dritter satz.");

        // Formal capitalizes and adds trailing '.'
        let formal = apply_deterministic_dictation_style(
            "vielen dank für das update",
            &DeterministicStyleOptions {
                style: DictationStyle::Formal,
                category: DictationAppCategory::Email,
                ..Default::default()
            },
        );
        assert_eq!(formal, "Vielen dank für das update.");

        // Excited turns trailing '.' into '!', keeps '?'
        let excited = apply_deterministic_dictation_style(
            "das klingt großartig.",
            &DeterministicStyleOptions {
                style: DictationStyle::Excited,
                category: DictationAppCategory::PersonalChat,
                ..Default::default()
            },
        );
        assert_eq!(excited, "Das klingt großartig!");

        let excited_q = apply_deterministic_dictation_style(
            "kommst du mit?",
            &DeterministicStyleOptions {
                style: DictationStyle::Excited,
                category: DictationAppCategory::PersonalChat,
                ..Default::default()
            },
        );
        assert_eq!(excited_q, "Kommst du mit?");

        // Single-line flattens '\n' and strips trailing '.' without touching '3.5' or '?'
        let sl = apply_deterministic_dictation_style(
            "Release 3.5\nalles bereit.",
            &DeterministicStyleOptions {
                style: DictationStyle::Formal,
                category: DictationAppCategory::Email,
                is_single_line: true,
                ..Default::default()
            },
        );
        assert_eq!(sl, "Release 3.5 alles bereit");

        let sl_q = apply_deterministic_dictation_style(
            "Release 3.5?",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                is_single_line: true,
                ..Default::default()
            },
        );
        assert_eq!(sl_q, "Release 3.5?");

        // Mid-sentence cursor prepends space & lowercases non-protected first word, keeps Kubernetes
        let cursor_plain = apply_deterministic_dictation_style(
            "Morgen früh",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                text_before_cursor: "Ich treffe".into(),
                ..Default::default()
            },
        );
        assert_eq!(cursor_plain, " morgen früh");

        let cursor_with_space = apply_deterministic_dictation_style(
            "Morgen früh",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                text_before_cursor: "Ich treffe ".into(),
                ..Default::default()
            },
        );
        assert_eq!(cursor_with_space, "morgen früh");

        let cursor_protected = apply_deterministic_dictation_style(
            "Kubernetes morgen",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                text_before_cursor: "Ich treffe".into(),
                protected_terms: vec!["Kubernetes".into()],
                ..Default::default()
            },
        );
        assert_eq!(cursor_protected, " Kubernetes morgen");

        // Filler stripping removes "ähm" without corrupting German preposition "um 15 Uhr"
        let fillers = apply_deterministic_dictation_style(
            "Ähm, wir treffen uns um 15 Uhr",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(fillers, "Wir treffen uns um 15 Uhr");

        // CodeTerminal leaves technical input completely untouched
        let code = apply_deterministic_dictation_style(
            "useState(myVar)",
            &DeterministicStyleOptions {
                style: DictationStyle::VeryCasual,
                category: DictationAppCategory::CodeTerminal,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(code, "useState(myVar)");
    }

    #[test]
    fn auto_add_detector_learns_names_including_short_dictations_and_rejects_rewrites_and_stopwords(
    ) {
        // 1-word dictation
        let c1 = detect_auto_add_spelling_correction("Kubernetis", "", "", "Kubernetes", &[], &[]);
        assert_eq!(
            c1,
            Some(AutoAddCandidate {
                old_term: "Kubernetis".into(),
                new_term: "Kubernetes".into(),
                store_misspelling: true,
            })
        );

        // 2-word dictation: "Hi Shavon" -> "Hi Siobhan"
        let c2 = detect_auto_add_spelling_correction("Hi Shavon", "", "", "Hi Siobhan", &[], &[]);
        assert_eq!(
            c2,
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );

        // 2->1 dictation: "Wir bauen mit tech toe" -> "Wir bauen mit Tekto"
        let c3 = detect_auto_add_spelling_correction(
            "Wir bauen mit tech toe",
            "",
            "",
            "Wir bauen mit Tekto",
            &[],
            &[],
        );
        assert_eq!(
            c3,
            Some(AutoAddCandidate {
                old_term: "tech toe".into(),
                new_term: "Tekto".into(),
                store_misspelling: true,
            })
        );

        // Common old word "block" -> "Blokk": learns term, does NOT store misspelling
        let c4 = detect_auto_add_spelling_correction(
            "Wir nutzen block für Zahlungen",
            "",
            "",
            "Wir nutzen Blokk für Zahlungen",
            &[],
            &[],
        );
        assert_eq!(
            c4,
            Some(AutoAddCandidate {
                old_term: "block".into(),
                new_term: "Blokk".into(),
                store_misspelling: false,
            })
        );

        // Rewording with stopword/dissimilar word rejected
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Das war gut",
                "",
                "",
                "Das war schlecht",
                &[],
                &[],
            ),
            None
        );

        // Whole sentence rewrite rejected
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Ich schicke dir morgen den Bericht",
                "",
                "",
                "Wir verschieben das Treffen auf nächste Woche",
                &[],
                &[],
            ),
            None
        );

        // Scattered edits in a single dictation rejected
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Hi Shavon, wir nutzen Kubernetis",
                "",
                "",
                "Hi Siobhan, wir nutzen Kubernetes",
                &[],
                &[],
            ),
            None
        );

        // Suppressed term always rejected (even if store_misspelling would be true)
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Hi Shavon",
                "",
                "",
                "Hi Siobhan",
                &[],
                &["siobhan".into()],
            ),
            None
        );

        // Pre-flight ruling: existing term WITH store_misspelling == true returns Some(...)
        let existing_with_misspelling = detect_auto_add_spelling_correction(
            "Hi Shavon",
            "",
            "",
            "Hi Siobhan",
            &["Siobhan".into()],
            &[],
        );
        assert_eq!(
            existing_with_misspelling,
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );

        // Pre-flight ruling: existing term WITH store_misspelling == false returns None
        let existing_no_misspelling = detect_auto_add_spelling_correction(
            "Wir nutzen block für Zahlungen",
            "",
            "",
            "Wir nutzen Blokk für Zahlungen",
            &["Blokk".into()],
            &[],
        );
        assert_eq!(existing_no_misspelling, None);

        // Anchored via baseline_prefix/baseline_suffix when field has existing text before/after paste
        let anchored = detect_auto_add_spelling_correction(
            "Hi Shavon",
            "Betreff: Sync\n\n",
            "\n\nViele Grüße",
            "Betreff: Sync\n\nHi Siobhan\n\nViele Grüße",
            &[],
            &[],
        );
        assert_eq!(
            anchored,
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );

        // Missing baseline anchor rejects conservatively instead of diffing the whole document
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Hi Shavon",
                "Expected prefix: ",
                "",
                "Completely different field contents Hi Siobhan",
                &[],
                &[],
            ),
            None
        );
    }

    #[test]
    fn extract_smart_context_name_hints_extracts_names_and_jargon_without_ui_chrome() {
        let hints = extract_smart_context_name_hints(
            "Siobhan Murphy - Slack",
            "To: Siobhan Murphy <siobhan@acme.io>\nDiscussing Tekto and ScreenCaptureKit with Q3 OKR\nSecret: [REDACTED_API_KEY]",
            8,
        );
        assert!(hints.iter().any(|h| h == "Siobhan Murphy"));
        assert!(hints.iter().any(|h| h == "ScreenCaptureKit"));
        assert!(hints.iter().any(|h| h == "Tekto"));
        assert!(hints.iter().any(|h| h == "OKR"));
        assert!(!hints.iter().any(|h| h.eq_ignore_ascii_case("Slack")));
        assert!(!hints.iter().any(|h| h.contains("REDACTED")));
        assert!(hints.len() <= 8);
    }

    #[test]
    fn auto_add_detector_handles_case_only_punctuation_deletion_urls_and_one_sided_anchors() {
        // Case-only edit learns new term without storing a redundant misspelling
        let case_only =
            detect_auto_add_spelling_correction("kubernetes", "", "", "Kubernetes", &[], &[]);
        assert_eq!(
            case_only,
            Some(AutoAddCandidate {
                old_term: "kubernetes".into(),
                new_term: "Kubernetes".into(),
                store_misspelling: false,
            })
        );
        // Same case-only edit returns None if Kubernetes already exists
        assert_eq!(
            detect_auto_add_spelling_correction(
                "kubernetes",
                "",
                "",
                "Kubernetes",
                &["Kubernetes".into()],
                &[],
            ),
            None
        );

        // Punctuation-only, pure deletion, pure addition, URL, pure number, weekday swap -> None
        assert_eq!(
            detect_auto_add_spelling_correction("Hi Shavon", "", "", "Hi Shavon!", &[], &[]),
            None
        );
        assert_eq!(
            detect_auto_add_spelling_correction("Hi Shavon", "", "", "Hi", &[], &[]),
            None
        );
        assert_eq!(
            detect_auto_add_spelling_correction("Hi", "", "", "Hi Siobhan", &[], &[]),
            None
        );
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Visit https://example.com",
                "",
                "",
                "Visit https://tekto.dev",
                &[],
                &[],
            ),
            None
        );
        assert_eq!(
            detect_auto_add_spelling_correction("Version 123", "", "", "Version 124", &[], &[]),
            None
        );
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Meeting am Montag",
                "",
                "",
                "Meeting am Freitag",
                &[],
                &[],
            ),
            None
        );

        // Prefix-only anchor (pasted at end of field) and suffix-only anchor (pasted at start)
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Hi Shavon",
                "An: Team\n",
                "",
                "An: Team\nHi Siobhan",
                &[],
                &[],
            ),
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Hi Shavon",
                "",
                "\nBeste Grüße",
                "Hi Siobhan\nBeste Grüße",
                &[],
                &[],
            ),
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );
    }

    #[test]
    fn extract_anchored_span_scans_all_suffixes_and_overlapping_anchors() {
        // Short space suffix that also occurs inside the pasted text
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Hi Shavon",
                "Hallo, ",
                " ",
                "Hallo, Hi Siobhan ",
                &[],
                &[],
            ),
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );

        // Short period suffix when pasted text already contains a sentence period
        assert_eq!(
            detect_auto_add_spelling_correction(
                "Satz 1. Hi Shavon",
                "Betreff: Sync\n",
                ".",
                "Betreff: Sync\nSatz 1. Hi Siobhan.",
                &[],
                &[],
            ),
            Some(AutoAddCandidate {
                old_term: "Shavon".into(),
                new_term: "Siobhan".into(),
                store_misspelling: true,
            })
        );

        // Overlapping prefix anchor ("aa" inside "aaa") does not skip the closer span
        assert_eq!(
            extract_anchored_span("Hi Shavon", "aa", ".", "aaaHi Siobhan."),
            Some("Hi Siobhan")
        );
    }

    #[test]
    fn strip_spoken_fillers_handles_consecutive_and_post_newline_fillers() {
        // Consecutive fillers at start of dictation
        let consecutive = apply_deterministic_dictation_style(
            "Ähm, äh, wir treffen uns",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(consecutive, "Wir treffen uns");

        // Triple consecutive fillers + German preposition "um 15 Uhr" preserved
        let triple = apply_deterministic_dictation_style(
            "Ähm, äh, um, wir treffen uns um 15 Uhr",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(triple, "Wir treffen uns um 15 Uhr");

        // Filler immediately after newline (both LF and CRLF)
        let after_nl = apply_deterministic_dictation_style(
            "Hallo.\nÄhm, wir kommen gleich",
            &DeterministicStyleOptions {
                style: DictationStyle::Formal,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(after_nl, "Hallo.\nWir kommen gleich.");

        let after_crlf = apply_deterministic_dictation_style(
            "Hallo.\r\nÄhm, wir kommen gleich",
            &DeterministicStyleOptions {
                style: DictationStyle::Formal,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(after_crlf, "Hallo.\r\nWir kommen gleich.");

        let after_nl_consecutive = apply_deterministic_dictation_style(
            "Hallo.\nÄhm, äh, wir kommen gleich",
            &DeterministicStyleOptions {
                style: DictationStyle::Formal,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(after_nl_consecutive, "Hallo.\nWir kommen gleich.");

        // Filler inside backtick protected span stays untouched while outer filler is stripped
        let protected = apply_deterministic_dictation_style(
            "Nutze `foo ähm bar` und ähm weiter",
            &DeterministicStyleOptions {
                style: DictationStyle::Auto,
                strip_fillers: true,
                ..Default::default()
            },
        );
        assert_eq!(protected, "Nutze `foo ähm bar` und weiter");
    }
}
