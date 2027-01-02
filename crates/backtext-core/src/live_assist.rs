//! Live answer help: pure logic for the answer card (shortcut) and the cheat sheet.
use crate::models::{AudioChannel, TranscriptSegment};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const DEFAULT_LIVE_ASSIST_SHORTCUT: &str = "Alt+Shift+Space";
pub const DEFAULT_CHEAT_SHEET_SHORTCUT: &str = "Alt+Shift+S";
/// How much of the conversation the answer card looks at.
pub const DIALOGUE_WINDOW_MS: u64 = 90_000;
pub const MAX_CHEAT_SHEET_ENTRIES: usize = 20;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LiveAssistSettings {
    /// Empty = not assigned.
    pub shortcut: String,
    pub cheat_sheet_shortcut: String,
    /// Hides both overlays while the user shares a screen, or when that cannot be determined.
    pub hide_while_sharing: bool,
    /// Empty = same provider and model as the chat.
    pub llm_provider: String,
    pub llm_model: String,
}

impl Default for LiveAssistSettings {
    fn default() -> Self {
        Self {
            shortcut: DEFAULT_LIVE_ASSIST_SHORTCUT.into(),
            cheat_sheet_shortcut: DEFAULT_CHEAT_SHEET_SHORTCUT.into(),
            hide_while_sharing: true,
            llm_provider: String::new(),
            llm_model: String::new(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheatSheetEntry {
    pub id: String,
    pub question: String,
    pub answer: String,
    pub points: Vec<String>,
    /// Other words a client might use for the same question.
    pub keywords: Vec<String>,
    /// Where the suggestion came from, e.g. a meeting title. Empty = general knowledge.
    pub source: String,
    /// Only entries the user has checked are shown during a meeting.
    pub approved: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CheatSheet {
    pub meeting_id: String,
    pub entries: Vec<CheatSheetEntry>,
    pub generated_at: Option<DateTime<Utc>>,
}

impl CheatSheet {
    pub fn approved(&self) -> Vec<CheatSheetEntry> {
        self.entries
            .iter()
            .filter(|e| e.approved)
            .cloned()
            .collect()
    }

    /// Trims, drops empty questions and caps the size. An entry without an answer is never approved.
    pub fn normalized(mut self) -> Self {
        let mut seen = HashSet::new();
        for e in &mut self.entries {
            e.question = clip(&e.question, 300);
            e.answer = clip(&e.answer, 800);
            e.source = clip(&e.source, 160);
            clean_list(&mut e.points, 5, 240);
            clean_list(&mut e.keywords, 12, 60);
            if e.answer.is_empty() {
                e.approved = false;
            }
        }
        self.entries
            .retain(|e| !e.question.is_empty() && !e.id.is_empty() && seen.insert(e.id.clone()));
        self.entries.truncate(MAX_CHEAT_SHEET_ENTRIES);
        self
    }
}

fn clip(text: &str, max: usize) -> String {
    text.trim().chars().take(max).collect()
}

fn clean_list(items: &mut Vec<String>, max_items: usize, max_chars: usize) {
    for item in items.iter_mut() {
        *item = clip(item, max_chars);
    }
    items.retain(|i| !i.is_empty());
    items.truncate(max_items);
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LiveAssistSource {
    /// Tag used inside the answer text, e.g. `Q1`.
    pub tag: String,
    pub label: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveAssistPhase {
    #[default]
    Idle,
    Listening,
    Answering,
    Done,
    NoQuestion,
    Error,
}

/// Whether the user currently shares their own screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScreenShareState {
    NotSharing,
    Sharing,
    /// The sensor or a permission is missing. Treated like `Sharing`.
    #[default]
    Unknown,
}

/// State of the answer card. Lives in memory only and is gone after the meeting.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct LiveAssistState {
    pub run_id: u64,
    pub visible: bool,
    pub meeting_id: Option<String>,
    pub phase: LiveAssistPhase,
    pub text: String,
    pub sources: Vec<LiveAssistSource>,
    /// Set when a checked cheat sheet entry answers the question.
    pub verified: Option<CheatSheetEntry>,
    pub error: Option<String>,
    /// Why the card was not shown or was hidden.
    pub blocked: Option<ScreenShareState>,
    /// Milliseconds from the key press to the first words of the answer.
    pub first_text_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CheatSheetOverlayState {
    pub visible: bool,
    pub meeting_id: Option<String>,
    pub entries: Vec<CheatSheetEntry>,
    pub matched_id: Option<String>,
    /// Why the list is hidden although the user opened it.
    pub blocked: Option<ScreenShareState>,
}

/// The segments of the last `window_ms`, oldest first.
pub fn recent_dialogue(segments: &[TranscriptSegment], window_ms: u64) -> Vec<&TranscriptSegment> {
    let latest = segments.iter().map(|s| s.end_ms).max().unwrap_or(0);
    let cutoff = latest.saturating_sub(window_ms);
    let mut recent: Vec<&TranscriptSegment> =
        segments.iter().filter(|s| s.end_ms >= cutoff).collect();
    recent.sort_by_key(|s| s.start_ms);
    recent
}

/// What the other side said last, at most `max_chars` from the end. In a meeting on site there is
/// no system audio, so the last words of anyone count.
pub fn last_heard(dialogue: &[&TranscriptSegment], max_chars: usize) -> String {
    let remote = dialogue
        .iter()
        .rev()
        .find(|s| s.channel == AudioChannel::System);
    let Some(seg) = remote.or(dialogue.last()) else {
        return String::new();
    };
    let chars: Vec<char> = seg.text.trim().chars().collect();
    let start = chars.len().saturating_sub(max_chars);
    chars[start..].iter().collect()
}

const STOPWORDS: &[&str] = &[
    "aber",
    "alle",
    "alles",
    "also",
    "and",
    "are",
    "auch",
    "auf",
    "aus",
    "bei",
    "beim",
    "bin",
    "bis",
    "bitte",
    "can",
    "das",
    "dass",
    "dem",
    "den",
    "denn",
    "der",
    "des",
    "die",
    "dies",
    "diese",
    "dieser",
    "does",
    "doch",
    "dann",
    "dazu",
    "durch",
    "ein",
    "eine",
    "einem",
    "einen",
    "einer",
    "eigentlich",
    "etwas",
    "for",
    "from",
    "für",
    "gibt",
    "haben",
    "hat",
    "have",
    "how",
    "ich",
    "ihr",
    "ihre",
    "ihnen",
    "ihrer",
    "immer",
    "ist",
    "jetzt",
    "kann",
    "kein",
    "keine",
    "können",
    "könnte",
    "könnten",
    "machen",
    "man",
    "mal",
    "mehr",
    "mich",
    "mir",
    "mit",
    "müssen",
    "nach",
    "nicht",
    "noch",
    "nur",
    "oder",
    "ohne",
    "our",
    "schon",
    "sehr",
    "sein",
    "sich",
    "sie",
    "sind",
    "soll",
    "sollen",
    "that",
    "the",
    "this",
    "und",
    "uns",
    "unser",
    "unsere",
    "vom",
    "von",
    "vor",
    "wann",
    "war",
    "warum",
    "was",
    "welche",
    "welcher",
    "wenn",
    "wer",
    "werden",
    "what",
    "when",
    "where",
    "which",
    "who",
    "why",
    "wie",
    "will",
    "wir",
    "wird",
    "with",
    "wo",
    "would",
    "wurde",
    "würde",
    "würden",
    "you",
    "your",
    "zum",
    "zur",
    "über",
];

/// Words that carry meaning, lower case, with common German and English endings removed.
pub fn content_tokens(text: &str) -> Vec<String> {
    let lowered = text.to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for word in lowered.split(|c: char| !c.is_alphanumeric()) {
        if word.chars().count() < 3 || STOPWORDS.contains(&word) {
            continue;
        }
        let stem = stem(word);
        if !out.contains(&stem) {
            out.push(stem);
        }
    }
    out
}

fn stem(word: &str) -> String {
    for suffix in ["ern", "en", "er", "es", "em", "e", "n", "s"] {
        if let Some(base) = word.strip_suffix(suffix) {
            if base.chars().count() >= 4 {
                return base.to_string();
            }
        }
    }
    word.to_string()
}

/// Equal stems, or one inside the other for German compounds ("lizenz" in "lizenzkosten").
fn same_word(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    short.chars().count() >= 5 && long.contains(short)
}

fn hits(wanted: &[String], heard: &[String]) -> usize {
    wanted
        .iter()
        .filter(|w| heard.iter().any(|h| same_word(w, h)))
        .count()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchStrength {
    /// Good enough to highlight the entry in the list.
    Hint,
    /// Good enough to show the entry as the answer without asking the AI.
    Sure,
}

/// The checked entry that fits what was heard. Returns nothing when two entries fit equally well.
pub fn match_cheat_sheet<'a>(
    entries: &'a [CheatSheetEntry],
    heard: &str,
) -> Option<(&'a CheatSheetEntry, MatchStrength)> {
    let heard = content_tokens(heard);
    if heard.is_empty() {
        return None;
    }
    let mut scored: Vec<(f32, MatchStrength, &CheatSheetEntry)> = entries
        .iter()
        .filter(|e| e.approved)
        .filter_map(|e| {
            let question = content_tokens(&e.question);
            let keywords: Vec<String> = content_tokens(&e.keywords.join(" "))
                .into_iter()
                .filter(|k| !question.contains(k))
                .collect();
            let q_hits = hits(&question, &heard);
            let k_hits = hits(&keywords, &heard);
            let coverage = q_hits as f32 / question.len().max(1) as f32;
            let strength = if q_hits >= 2 && coverage >= 0.66 {
                MatchStrength::Sure
            } else if q_hits + k_hits >= 2 {
                MatchStrength::Hint
            } else {
                return None;
            };
            Some((coverage + 0.25 * k_hits as f32, strength, e))
        })
        .collect();
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    let best = scored.first()?;
    if scored.get(1).is_some_and(|second| best.0 - second.0 < 0.1) {
        return None;
    }
    Some((best.2, best.1))
}

/// A piece of text from an earlier meeting with the same company.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssistPassage {
    pub label: String,
    pub text: String,
}

/// The passages that share the most (and the rarest) words with the question.
pub fn rank_passages(
    query: &str,
    passages: Vec<AssistPassage>,
    limit: usize,
) -> Vec<AssistPassage> {
    let query = content_tokens(query);
    let tokens: Vec<Vec<String>> = passages.iter().map(|p| content_tokens(&p.text)).collect();
    let total = passages.len() as f32;
    let weights: Vec<f32> = query
        .iter()
        .map(|q| {
            let found = tokens
                .iter()
                .filter(|t| t.iter().any(|w| same_word(q, w)))
                .count() as f32;
            (1.0 + total / (1.0 + found)).ln()
        })
        .collect();
    let mut scored: Vec<(f32, AssistPassage)> = passages
        .into_iter()
        .zip(&tokens)
        .map(|(p, words)| {
            let score = query
                .iter()
                .zip(&weights)
                .filter(|(q, _)| words.iter().any(|w| same_word(q, w)))
                .map(|(_, weight)| weight)
                .sum();
            (score, p)
        })
        .filter(|(score, _)| *score > 0.0)
        .collect();
    // Stable sort: equal scores keep their order, newest meeting first.
    scored.sort_by(|a, b| b.0.total_cmp(&a.0));
    scored.into_iter().take(limit).map(|(_, p)| p).collect()
}

/// Splits long text at line ends into pieces of about `max_chars`.
pub fn split_passages(label: &str, text: &str, max_chars: usize) -> Vec<AssistPassage> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut push = |piece: &mut String| {
        if !piece.trim().is_empty() {
            out.push(AssistPassage {
                label: label.to_string(),
                text: piece.trim().to_string(),
            });
        }
        piece.clear();
    };
    for line in text.lines() {
        let chars: Vec<char> = line.chars().collect();
        for part in chars.chunks(max_chars.max(1)) {
            if !current.is_empty() && current.chars().count() + part.len() > max_chars {
                push(&mut current);
            }
            current.extend(part);
        }
        current.push('\n');
    }
    push(&mut current);
    out
}

/// Reads the JSON list the AI returns for a cheat sheet. Suggestions are never pre-approved.
pub fn parse_cheat_sheet_suggestions(raw: &str) -> Vec<CheatSheetEntry> {
    #[derive(Deserialize)]
    struct Suggestion {
        question: String,
        #[serde(default)]
        answer: String,
        #[serde(default)]
        points: Vec<String>,
        #[serde(default)]
        keywords: Vec<String>,
        #[serde(default)]
        source: String,
    }
    let (Some(start), Some(end)) = (raw.find('['), raw.rfind(']')) else {
        return Vec::new();
    };
    if end < start {
        return Vec::new();
    }
    let items: Vec<serde_json::Value> = serde_json::from_str(&raw[start..=end]).unwrap_or_default();
    items
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Suggestion>(v).ok())
        .map(|s| CheatSheetEntry {
            id: format!("cs_{}", uuid::Uuid::new_v4().simple()),
            question: s.question,
            answer: s.answer,
            points: s.points,
            keywords: s.keywords,
            source: s.source,
            approved: false,
        })
        .collect()
}

/// `GEPRÜFT: <id>` means: a checked cheat sheet entry already answers the question.
pub fn parse_verified_id(text: &str) -> Option<&str> {
    let line = text.trim_start().lines().next()?;
    let rest = line.strip_prefix("GEPRÜFT:")?;
    rest.split_whitespace().next()
}

/// The part of a growing answer that may be shown: control lines stay hidden while they arrive.
pub fn displayable_answer(text: &str) -> &str {
    let trimmed = text.trim_start();
    let is_control = ["GEPRÜFT:", "KEINE FRAGE"]
        .iter()
        .any(|c| c.starts_with(trimmed) || trimmed.starts_with(c));
    if is_control {
        ""
    } else {
        trimmed
    }
}

pub fn is_no_question(text: &str) -> bool {
    text.trim_start().starts_with("KEINE FRAGE")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(channel: AudioChannel, start_s: u64, end_s: u64, text: &str) -> TranscriptSegment {
        TranscriptSegment {
            id: format!("s{start_s}"),
            meeting_id: "m".into(),
            speaker_label: "S".into(),
            speaker_name: "S".into(),
            person_id: None,
            channel,
            start_ms: start_s * 1000,
            end_ms: end_s * 1000,
            text: text.into(),
            confidence: 1.0,
        }
    }

    fn entry(id: &str, question: &str, keywords: &[&str]) -> CheatSheetEntry {
        CheatSheetEntry {
            id: id.into(),
            question: question.into(),
            answer: "Antwort".into(),
            keywords: keywords.iter().map(|k| k.to_string()).collect(),
            approved: true,
            ..Default::default()
        }
    }

    fn sheet() -> Vec<CheatSheetEntry> {
        vec![
            entry(
                "test",
                "Können wir die App vor dem Rollout testen?",
                &["Testumgebung", "ausprobieren", "Pilot"],
            ),
            entry(
                "betrieb",
                "Wer übernimmt den Betrieb nach dem Projekt?",
                &["Support", "Wartung"],
            ),
            entry("kosten", "Was kosten die Lizenzen?", &["Preis", "Budget"]),
        ]
    }

    #[test]
    fn dialogue_keeps_only_the_recent_part() {
        let all = [
            seg(AudioChannel::System, 0, 20, "alt"),
            seg(AudioChannel::Microphone, 100, 110, "neu"),
            seg(AudioChannel::System, 150, 160, "Frage?"),
        ];
        let recent = recent_dialogue(&all, DIALOGUE_WINDOW_MS);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].text, "neu");
        assert!(recent_dialogue(&[], DIALOGUE_WINDOW_MS).is_empty());
    }

    #[test]
    fn last_heard_prefers_the_other_side() {
        let all = [
            seg(AudioChannel::System, 0, 5, "Was kostet das?"),
            seg(AudioChannel::Microphone, 6, 8, "Moment"),
        ];
        let refs: Vec<_> = all.iter().collect();
        assert_eq!(last_heard(&refs, 200), "Was kostet das?");
        assert_eq!(last_heard(&refs, 4), "das?");
        assert_eq!(last_heard(&refs[1..], 200), "Moment");
        assert_eq!(last_heard(&[], 200), "");
    }

    #[test]
    fn cheat_sheet_matches_paraphrases_but_not_small_talk() {
        let entries = sheet();
        let hit = |heard: &str| match_cheat_sheet(&entries, heard).map(|(e, s)| (e.id.clone(), s));
        assert_eq!(
            hit("Und wer übernimmt dann den Betrieb nach dem Projekt?"),
            Some(("betrieb".into(), MatchStrength::Sure))
        );
        assert_eq!(
            hit("Gibt es eine Testumgebung, in der wir das ausprobieren können?"),
            Some(("test".into(), MatchStrength::Hint))
        );
        assert_eq!(hit("Hört ihr mich alle gut?"), None);
        assert_eq!(hit("Wie geht es mit dem Projekt weiter?"), None);
        assert_eq!(hit(""), None);
    }

    #[test]
    fn unchecked_and_ambiguous_entries_never_match() {
        let mut entries = sheet();
        entries[1].approved = false;
        assert!(
            match_cheat_sheet(&entries, "Wer übernimmt den Betrieb nach dem Projekt?").is_none()
        );
        let twins = [
            entry("a", "Was kosten die Lizenzen?", &[]),
            entry("b", "Was kosten die Lizenzen?", &[]),
        ];
        assert!(match_cheat_sheet(&twins, "Was kosten die Lizenzen?").is_none());
    }

    #[test]
    fn passages_are_split_and_ranked() {
        let long = "Zeile eins\n".repeat(50);
        let parts = split_passages("T", &long, 100);
        assert!(parts.len() > 4 && parts.iter().all(|p| p.text.chars().count() <= 110));
        assert_eq!(split_passages("T", &"ä".repeat(250), 100).len(), 3);

        let p = |label: &str, text: &str| AssistPassage {
            label: label.into(),
            text: text.into(),
        };
        let ranked = rank_passages(
            "Was kosten die Lizenzen?",
            vec![
                p("a", "Urlaub und Wetter"),
                p("b", "Lizenzkosten wurden mit dem Einkauf besprochen"),
                p("c", "Das Projekt startet im Mai"),
            ],
            5,
        );
        assert_eq!(ranked.len(), 1);
        assert_eq!(ranked[0].label, "b");
    }

    #[test]
    fn suggestions_survive_text_around_the_json() {
        let raw = "Hier:\n```json\n[{\"question\":\"A?\",\"answer\":\"B\",\"approved\":true},{\"foo\":1}]\n```";
        let got = parse_cheat_sheet_suggestions(raw);
        assert_eq!(got.len(), 1);
        assert!(!got[0].approved && got[0].id.starts_with("cs_"));
        assert!(parse_cheat_sheet_suggestions("] kaputt [").is_empty());
    }

    #[test]
    fn normalizing_drops_empty_entries_and_unapproves_missing_answers() {
        let mut no_answer = entry("x", " Frage? ", &["", " a "]);
        no_answer.answer = "  ".into();
        let sheet = CheatSheet {
            entries: vec![
                no_answer,
                entry("y", "  ", &[]),
                entry("x", "Doppelt?", &[]),
            ],
            ..Default::default()
        }
        .normalized();
        assert_eq!(sheet.entries.len(), 1);
        assert_eq!(sheet.entries[0].question, "Frage?");
        assert_eq!(sheet.entries[0].keywords, vec!["a"]);
        assert!(!sheet.entries[0].approved);
    }

    #[test]
    fn control_lines_are_recognised() {
        assert_eq!(parse_verified_id("GEPRÜFT: cs_1\n"), Some("cs_1"));
        assert_eq!(parse_verified_id("FRAGE: GEPRÜFT: x"), None);
        assert!(is_no_question("KEINE FRAGE"));
        for hidden in ["", "GEPR", "GEPRÜFT: cs", "KEINE"] {
            assert_eq!(displayable_answer(hidden), "");
        }
        assert_eq!(displayable_answer("FRAGE: x"), "FRAGE: x");
    }
}
