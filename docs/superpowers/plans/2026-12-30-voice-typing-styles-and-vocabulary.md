# Voice Typing Styles, Smart Context, Dictionary, Replacements & Auto-Add Words Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Complete `backtext`'s Voice Typing with Granola-parity App-Category Dictation Styles, lightweight text-only Smart Context, an extended unified Dictionary with Misspelling corrections, spoken Replacements, and post-paste Auto-Add Words with HUD Undo.

**Architecture:** Two small macOS Swift AX probes (`observe-dictation-context`, `read-focused-text`) run asynchronously without affecting the ~30 ms microphone startup latency, while all classification, replacement, misspelling, style-formatting, and post-paste correction-diff logic lives in pure, fully unit-tested Rust (`crates/backtext-core/src/dictation.rs`). Settings (`smart_context`, `auto_add_words`, `app_styles`, `replacements`) persist backward-compatibly in `AiProviderSettings` (`kv_settings`), while `custom_vocabulary` is extended via idempotent SQLite migration `v6` (`misspellings_json`, `source`, `use_count`, `last_used_at`) and shared across Voice Typing, Meeting Transcription, Vision OCR, and `cloud_sync`.

**Tech Stack:** Rust (workspace crates `backtext-core`, `backtext-storage`, `backtext-platform`, `backtext-ai`, `src-tauri`), SQLite/SQLCipher (`rusqlite`), native Swift (`macos-sensor/Sources/main.swift` AXUIElement/AppKit), React 18 + TypeScript + Vite + Vitest.

**Spec:** `docs/superpowers/specs/2026-12-30-voice-typing-styles-and-vocabulary-design.md`

## Global Constraints

- **Typed RPC Contract Parity:** Every RPC command in `src-tauri/src/controller/rpc.rs` (exact 12-space indent before `"cmd" =>`) must exist 1:1 in `src/lib/rpcContract.ts` (exact 2-space indent before `cmd: {`); never pass explicit generics to `callRpc(...)` outside `src/lib/ipc.ts`.
- **SQLite Schema Migrations:** Idempotent via `exec_idempotent_alter`, bump `LATEST_SCHEMA_VERSION` from `5` to `6`, fail-closed on unknown newer versions; `cloud_sync.rs` must deserialize legacy payloads cleanly via `#[serde(default)]`.
- **Swift Sensor Hygiene (`macos-sensor/Sources/main.swift`):** No `swiftc` on Linux — keep Swift changes minimal, isolated, strongly typed, UTF-16 `NSString`/`CFRange`-safe, and free of non-existent AppKit symbols.
- **Latency, Privacy & Battery Invariants:** Microphone startup stays ~30 ms (Smart Context runs concurrently after `start_dictation_capture`); 0 idle timers/pollers/rAF loops when hidden; `AXSecureTextField` fails closed completely (raw STT paste only, no Smart Context/LLM/history/tasks/Auto-Add); Privacy Shield blocks text reading and Auto-Add fail-closed; secret scrubber runs before any text reaches STT hints or LLMs.
- **Styles Guardrail & Dictionary Limits:** Styles only alter capitalization, punctuation, and spacing (never content words); Dictionary entries are 2–50 Unicode chars, max 6 words, max 300 entries; Auto-Add never maps common DE/EN words as global auto-misspellings.
- **UI & Docs:** Bilingual UI (`de` default, `en` supported) using Warm Linen / Graphite Slate tokens (`src/styles/tokens.css`, no purple/neon); update `AGENTS.md` in the same PR.

## Review Focus

1. **UTF-8 / Umlaut / Emoji cursor offsets & word boundaries:** German umlauts (`ä/ö/ü/ß`), accented names (`René`), and emoji in `AXValue` (`NSString` UTF-16 `CFRange` vs Rust UTF-8) or word-boundary replacements (`Büro`, `Überblick`) must never panic, slice mid-codepoint, or miss boundaries. *(Pinned in Task 1 & Task 3)*
2. **Overlapping / chained misspellings & replacements under `VeryCasual`:** Multi-word triggers/misspellings (`"tech toe"` vs `"tech"`, `"my email"` → `"luka@example.com"`) must match longest-first in a single pass without recursive double-expansion, and expanded emails/URLs/acronyms must remain protected from `VeryCasual` lowercasing or period removal. *(Pinned in Task 1)*
3. **Single-line fields & mid-sentence cursor continuation with decimals:** Single-line fields (`AXTextField`, search/subject) must flatten newlines and strip trailing prose `.` without breaking decimals (`3.5`, `19.00`) or `?`; mid-sentence continuation after `"Ich treffe"` or `"Hallo, "` must insert a leading space only when missing and lowercase the first non-protected word without lowercasing `"Kubernetes"` or `"Luka"`. *(Pinned in Task 1 & Task 4)*
4. **Auto-Add Words false positives & lossless Undo on existing manual entries:** Rewording (`"gut"` → `"schlecht"`), whole-sentence edits, half-typed intermediate ticks (`"Siobh"`), or clicking Undo on an auto-added misspelling attached to an existing manual vocabulary entry must never pollute the dictionary, delete the manual entry, or re-learn the undone term in the same session. *(Pinned in Task 1 & Task 5)*
5. **Fail-closed `AXSecureTextField` & concurrent HUD toast/dictation race:** Dictating into a password field must bypass Smart Context, LLM polish, replacements, `dictation_history`, `context_tasks`, and Auto-Add; starting a new dictation while the 5 s Auto-Add Undo toast pill is showing must cancel the toast hide timer cleanly and show active recording without stealing focus. *(Pinned in Task 5 & Task 7)*

---

## File Structure Map

| File | Action | Responsibility |
|---|---|---|
| `crates/backtext-core/src/models.rs` | Modify | `DictationStyle`, `DictationAppCategory`, `DictationAppStyles`, `DictationReplacement`, extended `VocabularyEntry` & `AiProviderSettings` |
| `crates/backtext-core/src/events.rs` | Modify | `BacktextEvent::DictationWordAutoAdded` |
| `crates/backtext-core/src/dictation.rs` | Create | Pure Rust engine: vocabulary validation, app/URL classifier, Smart-Context name hint extractor, misspelling/replacement appliers, deterministic style formatter, Auto-Add spelling correction detector + stopwords |
| `crates/backtext-core/src/lib.rs` | Modify | Export `pub mod dictation; pub use dictation::*;` |
| `crates/backtext-storage/src/migrations.rs` | Modify | Schema `v6` (`misspellings_json`, `source`, `use_count`, `last_used_at` on `custom_vocabulary`) |
| `crates/backtext-storage/src/settings.rs` | Modify | Updated vocabulary CRUD, `find_vocabulary_by_term_ci`, `record_vocabulary_usage`, `remove_vocabulary_misspelling` |
| `crates/backtext-storage/src/cloud_sync.rs` | Modify | Sync all 4 new `custom_vocabulary` columns backward-compatibly |
| `crates/backtext-storage/src/seed.rs` | Modify | Default values for new `VocabularyEntry` fields |
| `crates/backtext-platform/src/traits.rs` | Modify | `DictationTargetContext`, `FocusedFieldSnapshot`, default `PlatformSensors` methods |
| `crates/backtext-platform/src/macos.rs` | Modify | Invoke `observe-dictation-context` & `read-focused-text` sensor subcommands |
| `macos-sensor/Sources/main.swift` | Modify | Implement `observe-dictation-context` & `read-focused-text` AX probes |
| `crates/backtext-ai/src/lib.rs` | Modify | `DictationSmartContext`, layered prompt/offline pipeline in `polish_dictation_text_with_options`, misspelling hints in `polish_meeting_transcript` |
| `crates/backtext-ai/src/stt.rs` | Modify | Deepgram `nova-3` `keyterm` parameter support from `vocabulary_prompt` |
| `src-tauri/src/controller/mod.rs` | Modify | `smart_context_handle` on `ActiveDictationState`, `active_auto_learn_handle` + `recently_undone_terms` on `AppController` |
| `src-tauri/src/controller/dictation.rs` | Modify | Parallel Smart Context + fail-closed Privacy Gate, secure-field bypass, post-paste Auto-Add watcher + `undo_auto_added_vocabulary` |
| `src-tauri/src/controller/recording.rs` | Modify | Apply `apply_vocabulary_misspellings` + `record_vocabulary_usage` on meeting transcript segments |
| `src-tauri/src/controller/rpc.rs` | Modify | Extended `save_ai_settings` & `upsert_vocabulary` + new `undo_auto_added_vocabulary` |
| `src-tauri/src/lib.rs` | Modify | Route `DictationWordAutoAdded` to `main` & `dictation`, show non-activating 5 s HUD pill via `hud_gen` |
| `src/types.ts` | Modify | TS interfaces for styles, replacements, extended `VocabularyEntry` & `AiProviderSettings`, `DictationWordAutoAddedPayload` |
| `src/lib/rpcContract.ts` | Modify | 1:1 RPC types for `upsert_vocabulary` & `undo_auto_added_vocabulary` |
| `src/hooks/useBacktextEventStream.ts` | Modify | Refresh vocabulary in `MainApp` on `dictation_word_auto_added` |
| `src/App.tsx` | Modify | Pass `vocabulary`, `onUpsertVocabulary`, `onDeleteVocabulary` to `SettingsView` & `PersonalizationView` |
| `src/components/DictationStylesSection.tsx` | Create | New Voice Typing *Stile & Wörterbuch* UI (Smart Context/Auto-Add toggles, App Styles with live hover previews, Dictionary + Misspellings, Replacements) |
| `src/views/SettingsView.tsx` | Modify | Add 3rd sub-tab `#shortcuts-subtab-styles` rendering `DictationStylesSection` |
| `src/views/PersonalizationView.tsx` | Modify | Show misspelling chips & `Auto` badge, allow optional misspelling input |
| `src/components/DictationHud.tsx` | Modify | Render compact Auto-Add toast pill with `#hud-undo-auto-word-btn` across all HUD modes |
| `src/styles/app.css` | Modify | Warm Linen / Graphite Slate styles for App-Style rows, previews, dictionary chips & HUD Undo toast |
| `AGENTS.md` | Modify | Document Schema v6, new Swift probes, RPCs, and Voice Typing features |

---

### Task 1: Core Domain Models, Events & Pure Dictation Engine (`backtext-core`)

**Files:**
- Modify: `crates/backtext-core/Cargo.toml` (add `regex.workspace = true`)
- Modify: `crates/backtext-core/src/models.rs:150-160,862-958,1105-1161`
- Modify: `crates/backtext-core/src/events.rs:78-96`
- Create: `crates/backtext-core/src/dictation.rs`
- Modify: `crates/backtext-core/src/lib.rs:1-10`
- Modify: `crates/backtext-storage/src/seed.rs:368-405` (update existing `VocabularyEntry` literals)
- Modify: `crates/backtext-storage/src/settings.rs:132-166` (fill defaults temporarily until Task 2 adds SQL columns)
- Modify: `src-tauri/src/controller/rpc.rs:1160-1168` (fill defaults until Task 5 wires full args)

**Interfaces:**
- Consumes: `chrono::{DateTime, Utc}`, `serde::{Deserialize, Serialize}`, `regex::Regex` (verify `regex` is in `crates/backtext-core/Cargo.toml`; add workspace `regex` dependency if absent).
- Produces:
  - `DictationStyle` (`Auto | Formal | Casual | VeryCasual | Excited`), `DictationAppCategory` (`Email | WorkChat | PersonalChat | CodeTerminal | Other`), `DictationAppStyles { email, work_chat, personal_chat, other }`, `DictationReplacement { id, trigger, replacement }`.
  - `VocabularyEntry` fields: `misspellings: Vec<String>`, `source: String` (default `"manual"`), `use_count: u32`, `last_used_at: Option<DateTime<Utc>>`.
  - `AiProviderSettings` fields: `voice_typing_smart_context: bool` (default `true`), `voice_typing_auto_add_words: bool` (default `true`), `voice_typing_app_styles: DictationAppStyles`, `voice_typing_replacements: Vec<DictationReplacement>`.
  - `BacktextEvent::DictationWordAutoAdded { entry_id: String, term: String, replaced_from: Option<String>, added_misspelling_only: Option<String> }`.
  - Constants: `MAX_VOCABULARY_ENTRIES: usize = 300`, `MIN_VOCABULARY_TERM_CHARS: usize = 2`, `MAX_VOCABULARY_TERM_CHARS: usize = 50`, `MAX_VOCABULARY_TERM_WORDS: usize = 6`.
  - Functions in `backtext_core::dictation`:
    - `validate_vocabulary_term(raw: &str) -> Result<String, String>`
    - `normalize_misspellings(term: &str, raw: &[String]) -> Vec<String>`
    - `normalize_replacements(raw: Vec<DictationReplacement>) -> Vec<DictationReplacement>`
    - `classify_dictation_app(bundle_id: &str, app_name: &str, browser_url: Option<&str>) -> DictationAppCategory`
    - `extract_smart_context_name_hints(window_title: &str, snippet: &str, max_terms: usize) -> Vec<String>`
    - `apply_vocabulary_misspellings(text: &str, vocab: &[VocabularyEntry]) -> MisspellingApplyResult` (`{ text: String, matched_entry_ids: Vec<String> }`)
    - `apply_dictation_replacements(text: &str, replacements: &[DictationReplacement]) -> ReplacementApplyResult` (`{ text: String, expanded_literals: Vec<String> }`)
    - `apply_deterministic_dictation_style(text: &str, opts: &DeterministicStyleOptions) -> String` where `DeterministicStyleOptions { style: DictationStyle, category: DictationAppCategory, is_single_line: bool, text_before_cursor: String, protected_terms: Vec<String>, strip_fillers: bool }`
    - `detect_auto_add_spelling_correction(pasted_text: &str, baseline_prefix: &str, baseline_suffix: &str, updated_field_text: &str, existing_terms: &[String], suppressed_terms: &[String]) -> Option<AutoAddCandidate>` where `AutoAddCandidate { old_term: String, new_term: String, store_misspelling: bool }`
    - `is_common_stopword(word: &str) -> bool`

- [ ] **Step 1: Add `regex` to `crates/backtext-core/Cargo.toml` if missing, add new models/events, and write failing unit tests in `crates/backtext-core/src/dictation.rs`**

Write unit tests covering:
```rust
#[test]
fn classify_dictation_app_prioritizes_code_then_browser_url_then_native() {
    assert_eq!(classify_dictation_app("com.microsoft.VSCode", "Code", None), DictationAppCategory::CodeTerminal);
    assert_eq!(classify_dictation_app("com.google.Chrome", "Google Chrome", Some("https://github.dev/org/repo")), DictationAppCategory::CodeTerminal);
    assert_eq!(classify_dictation_app("com.google.Chrome", "Google Chrome", Some("https://mail.google.com/mail/u/0/#inbox")), DictationAppCategory::Email);
    assert_eq!(classify_dictation_app("com.apple.Safari", "Safari", Some("https://app.slack.com/client/T1/C1")), DictationAppCategory::WorkChat);
    assert_eq!(classify_dictation_app("com.google.Chrome", "Google Chrome", Some("https://web.whatsapp.com/")), DictationAppCategory::PersonalChat);
    assert_eq!(classify_dictation_app("com.apple.mail", "Mail", None), DictationAppCategory::Email);
    assert_eq!(classify_dictation_app("com.tinyspeck.slackmacgap", "Slack", None), DictationAppCategory::WorkChat);
    assert_eq!(classify_dictation_app("org.whispersystems.signal-desktop", "Signal", None), DictationAppCategory::PersonalChat);
    assert_eq!(classify_dictation_app("com.openai.chat", "ChatGPT", None), DictationAppCategory::Other);
}

#[test]
fn misspellings_and_replacements_longest_first_unicode_no_double_expansion() {
    // Review Focus #1 & #2: umlauts, multi-word "tech toe" wins over "tech", non-recursive replacements
    let vocab = vec![/* Tekto with misspellings ["tech toe", "tech"], Büro with ["buero"] */];
    let res = apply_vocabulary_misspellings("Wir nutzen tech toe im buero", &vocab);
    assert_eq!(res.text, "Wir nutzen Tekto im Büro");
    assert_eq!(res.matched_entry_ids.len(), 2);

    let repls = vec![
        DictationReplacement { id: "1".into(), trigger: "my email".into(), replacement: "luka@example.com".into() },
        DictationReplacement { id: "2".into(), trigger: "email".into(), replacement: "WRONG".into() },
    ];
    let r = apply_dictation_replacements("Send it to my email please", &repls);
    assert_eq!(r.text, "Send it to luka@example.com please");
    assert_eq!(r.expanded_literals, vec!["luka@example.com"]);
}

#[test]
fn deterministic_styles_preserve_code_urls_decimals_and_handle_single_line_and_cursor() {
    // Review Focus #2 & #3:
    // - VeryCasual lowercases prose, drops prose periods, keeps '?' + '3.5' + URL + 'Kubernetes' + email replacement
    // - Casual drops trailing '.' on short message, keeps '?'
    // - Formal capitalizes and adds trailing '.'
    // - Excited turns trailing '.' into '!', keeps '?'
    // - Single-line flattens '\n' and strips trailing '.' without touching '3.5' or '?'
    // - Mid-sentence cursor ("Ich treffe") prepends space & lowercases non-protected first word, but keeps "Kubernetes"
    // - CodeTerminal leaves "useState(myVar)" completely untouched
}

#[test]
fn auto_add_detector_learns_names_including_short_dictations_and_rejects_rewrites_and_stopwords() {
    // Review Focus #4:
    // - 1-word dictation: "Kubernetis" -> "Kubernetes" => Some(old="Kubernetis", new="Kubernetes", store_misspelling=true)
    // - 2-word dictation: "Hi Shavon" -> "Hi Siobhan" => Some(old="Shavon", new="Siobhan", store_misspelling=true)
    // - 2->1 dictation with common word: "Wir bauen mit tech toe" -> "Wir bauen mit Tekto" => Some(..., store_misspelling=true)
    // - Common old word "block" -> "Blokk" => Some(old="block", new="Blokk", store_misspelling=false)
    // - Rewording: "Das war gut" -> "Das war schlecht" => None
    // - Whole sentence rewrite => None
    // - Suppressed term (already undone) => None
    // - Anchored via baseline_prefix/baseline_suffix when field has existing text before/after paste
}
```

- [ ] **Step 2: Run test to verify it fails**

Run: `cargo test -p backtext-core dictation::tests`
Expected: FAIL with `unimplemented!` / missing module items.

- [ ] **Step 3: Implement models, event, and `crates/backtext-core/src/dictation.rs`**

Implementation requirements pinned by the spec:
- `validate_vocabulary_term`: trim, reject `< 2` or `> 50` `chars().count()`, reject `> 6` whitespace-separated words.
- `apply_vocabulary_misspellings` & `apply_dictation_replacements`: sort patterns by char length descending, build a single-pass alternating regex (Unicode-aware word boundaries `(?:^|[^\p{L}\p{N}_])` / `(?:$|[^\p{L}\p{N}_])` so umlauts and hyphens behave accurately) so replacements never recursively re-expand.
- `apply_deterministic_dictation_style`:
  - Identify protected spans (URLs, emails, backtick code, `camelCase`/`PascalCase`/`snake_case`, ALL-CAPS acronyms ≥ 2 letters, `protected_terms`, decimal numbers like `3.5`/`19.00`).
  - Handle `CodeTerminal` early (return trimmed text unchanged).
  - Flatten `\r?\n` to single spaces and strip trailing `.` (not `?`/`!`, not decimal) when `is_single_line`.
  - Apply cursor continuation when `text_before_cursor` ends with a non-sentence-ending token (letter/digit/`,`:`;`/`-`): prepend `" "` if `text_before_cursor` does not end with whitespace, and lowercase first char unless the first token is a protected span.
  - Apply `Formal` / `Casual` (short ≤ 120 chars & ≤ 2 sentences) / `VeryCasual` / `Excited` / `Auto`.
- `detect_auto_add_spelling_correction`:
  - Extract current span from `updated_field_text` using `baseline_prefix` and `baseline_suffix` (fallback to full `updated_field_text` if both empty).
  - Compute longest common prefix & suffix of word tokens (stripping outer punctuation) between `pasted_text` and extracted span; require exactly 1 contiguous replacement hunk with `1..=2` old words and `1..=2` new words.
  - For pasted texts with `>= 6` words, enforce `changed_words * 100 <= total_words * 35`; exempt `1..=5`-word dictations from the 35% cap.
  - Enforce dictionary term validation (`1..=3` words, contains alphabetic char, not URL/number), `!is_common_stopword(&new_term)`, not in `existing_terms` / `suppressed_terms` (Wait: if `new_term` IS in `existing_terms` AND `store_misspelling == true`, still return `Some(AutoAddCandidate)` so Task 5 can attach a newly learned misspelling without duplicating the entry — skip only when `new_term` is in `suppressed_terms`!).
  - Similarity gate: normalized Levenshtein ≥ `0.45` OR shared consonant skeleton (stripping vowels `a,e,i,o,u,ä,ö,ü,y` and collapsing adjacent duplicate consonants, length ≥ 3), OR proper-noun/jargon signature (CamelCase, ALL-CAPS, hyphenated, or capitalized mid-sentence) with Levenshtein ≥ `0.35`.
  - Set `store_misspelling = !old_term.split_whitespace().all(is_common_stopword) && !old_term.eq_ignore_ascii_case(&new_term)`.
- Update the 5 existing `VocabularyEntry { ... }` literal sites (`seed.rs`, `settings.rs`, `rpc.rs`) with default `misspellings: vec![]`, `source: "manual".into()`, `use_count: 0`, `last_used_at: None` so the full workspace compiles cleanly.

- [ ] **Step 4: Run tests and verify full workspace compiles**

Run: `cargo test -p backtext-core && cargo check --workspace`
Expected: PASS (all unit tests green, zero warnings).

- [ ] **Step 5: Commit**

```bash
git add crates/backtext-core/ crates/backtext-storage/src/seed.rs crates/backtext-storage/src/settings.rs src-tauri/src/controller/rpc.rs
git commit -m "feat(core): add dictation styles, replacements, misspellings & auto-add engine"
```

---

### Task 2: SQLite Schema Migration `v6`, Vocabulary Storage & Cloud Sync Parity (`backtext-storage`)

**Files:**
- Modify: `crates/backtext-storage/src/migrations.rs:5,13-40,116-127`
- Modify: `crates/backtext-storage/src/settings.rs:132-193`
- Modify: `crates/backtext-storage/src/cloud_sync.rs:689-705`
- Test: `crates/backtext-storage/src/tests.rs`

**Interfaces:**
- Consumes: `VocabularyEntry`, `AiProviderSettings` (with new defaults), `MAX_VOCABULARY_ENTRIES`, `normalize_misspellings` from `backtext-core`.
- Produces (on `StorageEngine`):
  - Schema `LATEST_SCHEMA_VERSION = 6` (`0006_vocabulary_misspellings_and_provenance`).
  - `list_vocabulary(&self) -> Result<Vec<VocabularyEntry>>` (reads all 10 columns).
  - `get_vocabulary_by_id(&self, id: &str) -> Result<Option<VocabularyEntry>>`.
  - `find_vocabulary_by_term_ci(&self, term: &str) -> Result<Option<VocabularyEntry>>`.
  - `upsert_vocabulary(&self, entry: &VocabularyEntry) -> Result<()>` (updates by `id` replacing fields when `id` exists; on `term` conflict case-insensitively merges `misspellings` without wiping existing ones; preserves existing `source` if `"manual"` unless explicitly edited).
  - `record_vocabulary_usage(&self, entry_ids: &[String]) -> Result<()>` (increments `use_count` and sets `last_used_at = Utc::now()`).
  - `remove_vocabulary_misspelling(&self, entry_id: &str, misspelling: &str) -> Result<bool>`.
  - `cloud_sync` roundtrips `misspellings`, `source`, `use_count`, `last_used_at` on `custom_vocabulary`.

- [ ] **Step 1: Write failing tests in `crates/backtext-storage/src/tests.rs`**

Add tests:
- `schema_v6_migrates_legacy_v5_vocabulary_preserving_rows_and_defaults` — creates a `v5` DB with a `custom_vocabulary` row, runs `apply_schema_migrations`, asserts `user_version == 6` and the row loads with `misspellings = []`, `source = "manual"`, `use_count = 0`, `last_used_at = None`.
- `vocabulary_upsert_merges_misspellings_tracks_usage_and_removes_single_misspelling` — inserts `"Tekto"` with `["tech toe"]`, upserts by term with `["Tecto"]` and asserts both misspellings exist, calls `record_vocabulary_usage` and asserts `use_count == 1` & `last_used_at.is_some()`, calls `remove_vocabulary_misspelling` for `"Tecto"` and asserts `"tech toe"` remains.
- `cloud_sync_roundtrips_vocabulary_misspellings_and_source` — exports a sync payload containing a vocabulary entry with `misspellings: ["Kubernetis"]`, `source: "auto_dictation"`, `use_count: 3`, applies to a replica DB, and asserts all fields match; also verifies legacy JSON without the 4 fields deserializes with defaults.

- [ ] **Step 2: Run storage tests to verify failure**

Run: `cargo test -p backtext-storage schema_v6_migrates`
Expected: FAIL (`LATEST_SCHEMA_VERSION` is still 5 / methods undefined).

- [ ] **Step 3: Implement migration `v6`, vocabulary storage methods, and `cloud_sync.rs` columns**

- In `migrations.rs`: bump `LATEST_SCHEMA_VERSION = 6`, add `Migration { version: 6, name: "0006_vocabulary_misspellings_and_provenance", apply: apply_v6_vocabulary_misspellings }` executing 4 `exec_idempotent_alter` statements (`misspellings_json`, `source`, `use_count`, `last_used_at`). Also update `0001_initial_schema.sql`? No — keep `0001_initial_schema.sql` unchanged and let migration `v6` alter it, matching the pattern of `v2`/`v4`/`v5`!
- In `settings.rs`: implement `get_vocabulary_by_id`, `find_vocabulary_by_term_ci`, `record_vocabulary_usage`, `remove_vocabulary_misspelling`, and update `list_vocabulary` & `upsert_vocabulary` (note: keep `upsert_vocabulary` returning `Result<()>` or `Result<VocabularyEntry>` — check all callers; returning `Result<()>` keeps `seed.rs` & existing callers zero-churn, and callers needing the entry can use `find_vocabulary_by_term_ci`!). Use `Result<()>` on `upsert_vocabulary` for clean backward compatibility.
- In `cloud_sync.rs`: update the `INSERT OR REPLACE INTO custom_vocabulary` statement to write all 10 columns (`misspellings_json`, `source`, `use_count`, `last_used_at`).

- [ ] **Step 4: Run storage test suite**

Run: `cargo test -p backtext-storage`
Expected: PASS (all existing & new tests pass).

- [ ] **Step 5: Commit**

```bash
git add crates/backtext-storage/
git commit -m "feat(storage): add schema v6 vocabulary misspellings, provenance & cloud sync parity"
```

---

### Task 3: Platform Sensor Contracts & macOS Swift Smart-Context / Focused-Field Probes (`backtext-platform` + `macos-sensor`)

**Files:**
- Modify: `crates/backtext-platform/src/traits.rs:248-351`
- Modify: `crates/backtext-platform/src/macos.rs` (implement `observe_dictation_context` & `read_focused_field_text` on `MacOsPlatformSensors`)
- Modify: `macos-sensor/Sources/main.swift` (add `handleObserveDictationContext`, `handleReadFocusedText`, and CLI dispatch cases)

**Interfaces:**
- Consumes: Existing `run_sensor_json`, `in_process_ax_trusted`, `isChromiumOrElectronApp`, `detectPrivateBrowserWindow`, `queryBrowserURL`, `axStringAttr`, `frontmostCGWindowTitle` in `macos-sensor/Sources/main.swift` and `crates/backtext-platform/src/macos.rs`.
- Produces:
  - `backtext_platform::DictationTargetContext` (fields from Spec §5.2A)
  - `backtext_platform::FocusedFieldSnapshot` (fields from Spec §5.2A including `is_private_browsing`, `app_bundle_id`, `app_name`, `window_title`, `browser_url`)
  - `PlatformSensors::observe_dictation_context(&self, target_pid: Option<i32>) -> anyhow::Result<Option<DictationTargetContext>>` (default `Ok(None)`)
  - `PlatformSensors::read_focused_field_text(&self, expected_pid: i32) -> anyhow::Result<Option<FocusedFieldSnapshot>>` (default `Ok(None)`)
  - Swift CLI subcommands: `observe-dictation-context [--pid <N>]` and `read-focused-text --pid <N>`.

- [ ] **Step 1: Write unit tests in `crates/backtext-platform/src/lib.rs` (or `traits.rs`) for JSON deserialization & edge cases**

Write tests verifying:
- `DictationTargetContext` & `FocusedFieldSnapshot` deserialize both full payloads and minimal no-AX/secure/focus-changed payloads cleanly (`#[serde(default)]`).
- Default trait implementations return `Ok(None)`.

- [ ] **Step 2: Run platform tests to verify failure**

Run: `cargo test -p backtext-platform dictation_context`
Expected: FAIL (types & trait methods not defined yet).

- [ ] **Step 3: Implement `traits.rs`, `macos.rs` bridge methods, and Swift subcommands in `macos-sensor/Sources/main.swift`**

Key Swift implementation details (audit every line carefully because Linux has no `swiftc`!):
- **Helper `sliceUTF16CursorWindow(_ text: String, location: Int, length: Int)`** *(Review Focus #1)*:
  - Cast `let ns = text as NSString`, clamp `loc = max(0, min(location, ns.length))`, `len = max(0, min(length, ns.length - loc))`.
  - Compute UTF-16 ranges safely with `ns.rangeOfComposedCharacterSequence(at:)` at slice boundaries so surrogate pairs (emoji) and combining marks are NEVER split mid-sequence!
  - Slice `before` (up to 300 UTF-16 units ending at `loc`), `selected` (`loc..<min(loc+len, loc+200)`), `after` (up to 200 UTF-16 units starting at `loc+len`).
- **`handleObserveDictationContext(targetPid: Int32?)`:**
  - Use `NSWorkspace.shared.frontmostApplication`. Return basic `{pid, app_bundle_id, app_name, window_title}` if `!isAccessibilityGranted()`.
  - Set `AXManualAccessibility` if `isChromiumOrElectronApp(bundleID:appName:)`.
  - Inspect `kAXFocusedUIElementAttribute`: check `role == "AXSecureTextField" || subrole == "AXSecureTextField"`. If secure: immediately emit payload with `is_secure_field: true` and empty text strings (never read `kAXValueAttribute` or walk window!).
  - Detect `isPrivate = detectPrivateBrowserWindow(...)`. If private: omit `browser_url` and `surrounding_snippet` and field texts (fail-closed!).
  - Otherwise read `kAXValueAttribute` + `kAXSelectedTextRangeAttribute` (`AXValueGetValue(rangeVal as! AXValue, .cfRange, &cfRange)`), `queryBrowserURL`, and a shallow bounded `collectShallowContextSnippet(win, maxDepth: 4, maxNodes: 60, maxChars: 1200)` skipping any `AXSecureTextField` node.
- **`handleReadFocusedText(expectedPid: Int32)`:**
  - Check `front.processIdentifier == expectedPid`; if not, emit `{"ok": false, "focus_changed": true, "pid": Int(front.processIdentifier)}`.
  - Read `app_bundle_id`, `app_name`, `window_title`, `is_private_browsing`, `browser_url` (omitted when private), and focused element role/subrole.
  - If `is_secure_field || is_private_browsing`: emit `{"ok": false, "focus_changed": false, "is_secure_field": ..., "is_private_browsing": ..., ...}` with empty `text`!
  - Else read `kAXValueAttribute` (capped to 8000 chars safely via `String(val.prefix(8000))`) + optional `cursor_offset` (`cfRange.location`), emit `ok: true`.
- Dispatch both subcommands in the bottom `switch cmd {` in `main.swift` (`case "observe-dictation-context":`, `case "read-focused-text":`).
- In `crates/backtext-platform/src/macos.rs`: implement `observe_dictation_context` & `read_focused_field_text` calling `self.run_sensor_json(...)` (with short timeout via `tokio::time::timeout(Duration::from_millis(500), ...)`) and deserializing via `serde_json::from_value`.

- [ ] **Step 4: Run platform tests & workspace check**

Run: `cargo test -p backtext-platform && cargo clippy -p backtext-platform --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/backtext-platform/ macos-sensor/Sources/main.swift
git commit -m "feat(platform): add lightweight dictation smart-context and focused-field AX probes"
```

---

### Task 4: AI Dictation Polish Prompt Layering, Deepgram Keyterms & Meeting Transcript Misspelling Parity (`backtext-ai`)

**Files:**
- Modify: `crates/backtext-ai/src/lib.rs:856-1095`
- Modify: `crates/backtext-ai/src/stt.rs:1546-1551,1627-1629,1646-1695`

**Interfaces:**
- Consumes: `DictationStyle`, `DictationAppCategory`, `DictationAppStyles`, `DictationReplacement`, `classify_dictation_app`, `apply_vocabulary_misspellings`, `apply_dictation_replacements`, `apply_deterministic_dictation_style`, `DeterministicStyleOptions` from `backtext-core`.
- Produces:
  - `pub struct DictationSmartContext { pub app_bundle_id: String, pub app_name: String, pub window_title: String, pub browser_url: Option<String>, pub app_category: DictationAppCategory, pub is_single_line: bool, pub is_secure_field: bool, pub privacy_text_blocked: bool, pub text_before_cursor: String, pub text_after_cursor: String, pub selected_text: String, pub surrounding_snippet: String }`
  - `pub struct DictationPolishOutcome { pub text: String, pub matched_vocabulary_ids: Vec<String> }`
  - `HybridAiEngine::polish_dictation_text_full(&self, storage: &StorageEngine, raw_text: &str, target_app: &str, polish_override: Option<&DictationPolishOverride>, screen_context: Option<&DictationScreenContext>, smart_context: Option<&DictationSmartContext>) -> Result<DictationPolishOutcome>` (keep existing `polish_dictation_text_with_options` delegating to it so existing callers/tests stay green!).
  - Pure prompt builder `build_dictation_polish_prompts(...) -> (String, String)` (so prompt precedence rules are 100% unit-testable offline without network calls!).
  - `extract_deepgram_keyterms(vocabulary_prompt: &str, max_terms: usize) -> Vec<String>` wired into `transcribe_deepgram` (`&keyterm=...` URL-encoded query params, capped at 50 terms).
  - Updated `polish_meeting_transcript` glossary prompt including `misspellings` (`Falschschreibung → Korrekt`).

- [ ] **Step 1: Write failing unit tests in `crates/backtext-ai/src/lib.rs` & `crates/backtext-ai/src/stt.rs`**

Tests to add:
- `dictation_polish_offline_applies_misspellings_replacements_and_app_style` — with `polish_mode = "off"` and `smart_context` in WhatsApp (`PersonalChat`, style `VeryCasual`) + replacement `"my email"` → `"luka@example.com"` + misspelling `"Kubernetis"` → `"Kubernetes"`, asserts final text is lowercase prose with `"Kubernetes"` and `"luka@example.com"` preserved, no trailing period, and `matched_vocabulary_ids` contains the Kubernetes entry ID.
- `dictation_polish_secure_field_returns_raw_text_untouched` — with `is_secure_field = true`, asserts replacements, misspellings, and styles are all skipped and `raw_text` is returned verbatim.
- `dictation_polish_prompt_precedence_matrix` — tests `build_dictation_polish_prompts`:
  1. Explicit Radial template (`bullets`) overrides `VeryCasual` app style while still injecting `<smart_context>` single-line & cursor info.
  2. `CodeTerminal` without Radial override injects strict `CodePreserve` directive overriding `clean`.
  3. `with_screen_context = true` includes App Style as tone/punctuation guidance WITHOUT the "niemals Wortwahl verändern" guardrail.
  4. Default `clean` + `Formal` in Email includes Email greeting/paragraph guidance + "nur Groß-/Kleinschreibung, Zeichensetzung und Absätze, niemals Wortwahl verändern" + immutable replacement literals.
  5. `privacy_text_blocked = true` omits `<smart_context>` window/cursor text while still applying `app_category` style.
- `deepgram_keyterms_extracted_and_encoded_safely` — in `stt.rs`, asserts `extract_deepgram_keyterms("Glossar & Teilnehmer: Backtext, Cohere Transcribe, Luka.", 50)` yields clean terms and `build_deepgram_listen_url` properly percent-encodes `keyterm=...`.

- [ ] **Step 2: Run tests to verify failure**

Run: `cargo test -p backtext-ai dictation_polish_ && cargo test -p backtext-ai deepgram_keyterms`
Expected: FAIL (new structs/functions not defined).

- [ ] **Step 3: Implement `polish_dictation_text_full`, `build_dictation_polish_prompts`, `polish_meeting_transcript` misspelling glossary, and Deepgram `keyterm` params**

- Follow Spec §5.4 precedence matrix verbatim.
- Pre-LLM: skip everything on `is_secure_field`. Otherwise run `apply_vocabulary_misspellings` and `apply_dictation_replacements`.
- Post-LLM safety net: re-apply `apply_vocabulary_misspellings`, re-apply `apply_dictation_replacements` (in case LLM preserved a raw trigger), apply single-line newline flatten + trailing `.` strip if `is_single_line`, apply cursor continuation leading space if `text_before_cursor` requires it, and enforce `VeryCasual` / `Casual` trailing-period safety (never altering `CodeTerminal` casing).
- In `polish_meeting_transcript` (`crates/backtext-ai/src/lib.rs:1035-1075`): format vocabulary entries with `misspellings` as `Term (oft falsch als: m1, m2)` inside the system prompt.
- In `crates/backtext-ai/src/stt.rs`: pass `vocabulary_prompt` into `transcribe_deepgram`, extract up to 50 keyterms (`2..=50` chars, excluding filler prefix `"Glossar & Teilnehmer:"`), append URL-encoded `&keyterm=...` query parameters.

- [ ] **Step 4: Run `backtext-ai` tests and clippy**

Run: `cargo test -p backtext-ai && cargo clippy -p backtext-ai --all-targets -- -D warnings`
Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add crates/backtext-ai/
git commit -m "feat(ai): wire smart context, app styles, replacements, Deepgram keyterms & transcript misspellings"
```

---

### Task 5: Controller Orchestration, Fail-Closed Privacy Gate, Auto-Add Watcher, Meeting Misspellings, RPCs & HUD Routing (`src-tauri`)

**Files:**
- Modify: `src-tauri/src/controller/mod.rs:141-190,260-320`
- Modify: `src-tauri/src/controller/dictation.rs:73-360,588-860`
- Modify: `src-tauri/src/controller/recording.rs:670-690,809-835,975-1005`
- Modify: `src-tauri/src/controller/rpc.rs:1139-1180,1547-1575`
- Modify: `src-tauri/src/lib.rs:1580-1725`
- Test: `src-tauri/src/controller/tests.rs`

**Interfaces:**
- Consumes: Task 1 (`backtext-core::dictation`), Task 2 (`StorageEngine` vocabulary methods), Task 3 (`PlatformSensors::observe_dictation_context`, `read_focused_field_text`), Task 4 (`HybridAiEngine::polish_dictation_text_full`, `DictationSmartContext`).
- Produces:
  - `AppController::undo_auto_added_vocabulary(&self, entry_id: &str, term: Option<&str>, added_misspelling_only: Option<&str>) -> Result<Vec<VocabularyEntry>>`
  - Extended RPC `"upsert_vocabulary"` (args: `id?`, `term`, `phoneticHint?`, `category?`, `projectTag?`, `misspellings?`, `source?`; validates 2–50 chars, max 6 words, max 300 entries).
  - Updated RPC `"save_ai_settings"` (normalizes `voice_typing_replacements` via `normalize_replacements`).
  - New RPC `"undo_auto_added_vocabulary"` (exact 12-space indent in `rpc.rs`).
  - Live `BacktextEvent::DictationWordAutoAdded` routed in `src-tauri/src/lib.rs` to `main` and `dictation`, showing the non-activating bottom pill for 5 s guarded by `hud_gen`.

- [ ] **Step 1: Write failing integration tests in `src-tauri/src/controller/tests.rs`**

Use a configurable mock `PlatformSensors` returning simulated dictation text + `DictationTargetContext` + a scripted sequence of `FocusedFieldSnapshot`s:
- `dictation_smart_context_applies_app_style_and_replacements_and_records_usage` — simulates Chrome on `web.whatsapp.com` (`PersonalChat` = `VeryCasual`), replacement `"my email"` → `"luka@example.com"`, misspelling `"Kubernetis"` → `"Kubernetes"`; asserts pasted text matches expected formatted string and `vocabulary.use_count == 1`.
- `dictation_secure_field_fails_closed_no_history_no_replacements_no_auto_add` *(Review Focus #5)* — simulates `is_secure_field = true`; asserts raw text pasted, `dictations` table remains empty (no history persisted), no `DictationWordAutoAdded` event emitted.
- `dictation_auto_add_words_learns_after_two_stable_ticks_and_undo_is_lossless_and_suppressed` *(Review Focus #4)*:
  1. New word: pasted `"Hi Shavon"`, baseline `"Msg: Hi Shavon"`, tick 1 `"Msg: Hi Siobh"` (unstable, ignored), tick 2 `"Msg: Hi Siobhan"`, tick 3 `"Msg: Hi Siobhan"` (stable!) → asserts `DictationWordAutoAdded` emitted, `"Siobhan"` stored with `source = "auto_dictation"` and `misspellings = ["Shavon"]`.
  2. Call `undo_auto_added_vocabulary` → asserts `"Siobhan"` removed and added to `recently_undone_terms` so a subsequent identical correction is NOT re-learned in the same session.
  3. Existing manual entry + new misspelling (`added_misspelling_only = Some("Kubernetis")`): calling `undo_auto_added_vocabulary` removes ONLY `"Kubernetis"` while keeping the manual `"Kubernetes"` entry intact!
- `dictation_auto_add_words_respects_privacy_shield_even_when_smart_context_is_off` — sets `voice_typing_smart_context = false`, `voice_typing_auto_add_words = true`, mock `read_focused_field_text` returns `is_private_browsing = true` (or blocked domain) → asserts Auto-Add exits immediately without learning.
- `meeting_transcription_applies_vocabulary_misspellings_and_tracks_usage` — verifies `recording.rs` applies `apply_vocabulary_misspellings` and bumps `use_count`.

- [ ] **Step 2: Run controller tests to verify failure**

Run: `cargo test -p backtext-desktop dictation_smart_context`
Expected: FAIL (new fields/methods not implemented).

- [ ] **Step 3: Implement Controller orchestration, Auto-Add watcher, Meeting misspelling hook, RPCs & `lib.rs` HUD routing**

- In `controller/mod.rs`:
  - Add `smart_context_handle: Option<tokio::task::JoinHandle<Option<backtext_ai::DictationSmartContext>>>` to `ActiveDictationState`.
  - Add `active_auto_learn_handle: Arc<Mutex<Option<tokio::task::JoinHandle<()>>>>` and `recently_undone_terms: Arc<Mutex<std::collections::HashSet<String>>>` to `AppController`.
- In `controller/dictation.rs`:
  - Abort `active_auto_learn_handle` at start of `start_dictation_with_options` and `cancel_dictation`.
  - Spawn `smart_context_handle` right after `start_dictation_capture` when `mode_clean == "system" && ai_settings.voice_typing_smart_context`: calls `observe_dictation_context(target_pid)`, runs `check_privacy_gate_with_shield`, enforces Spec §5.2C rules 1–3 (scrubbing text fields via `preview_filter_on_sample_with_shield` on allowed windows; clearing all text/URL/title on Privacy-Shield block or Private Browsing while keeping `app_category` from bundle ID; flagging `is_secure_field` on password fields).
  - In `stop_dictation`: await `smart_context_handle` with `600 ms` timeout; add `extract_smart_context_name_hints` to `vocab_prompt` (only if `!is_secure_field && !privacy_text_blocked`).
  - Call `polish_dictation_text_full(...)`. If `is_secure_field == true`: skip `insert_dictation_entry`, skip context-task extraction, skip Auto-Add watcher, paste raw text only!
  - Otherwise record `matched_vocabulary_ids` via `storage.record_vocabulary_usage`, persist `DictationEntry`, and if Auto-Add start conditions hold, spawn the post-paste watcher (configurable interval constant so tests run fast in ms via `#[cfg(test)]` timing constants: `1500 ms` / `2000 ms` in prod, `25 ms` / `25 ms` in `#[cfg(test)]`!).
  - Inside watcher: baseline read → ALWAYS run `check_privacy_gate_with_shield` on `FocusedFieldSnapshot` metadata → locate `cleaned_text` and capture `baseline_prefix` (≤ 64 chars) & `baseline_suffix` (≤ 64 chars) → poll up to 6 times, aborting on `focus_changed` / privacy block / secure field → require 2 consecutive identical `(old_term, new_term)` detections before persisting & emitting `BacktextEvent::DictationWordAutoAdded`!
- In `controller/recording.rs`:
  - After transcribing System (`line ~810`) and Mic (`line ~978`) utterances, run `apply_vocabulary_misspellings(&utt.text, &vocab)` on each utterance before echo-dedup/storing, and call `self.storage.record_vocabulary_usage(&matched_ids)` if non-empty.
- In `controller/rpc.rs`:
  - Update `"upsert_vocabulary"` (validate term via `validate_vocabulary_term`, normalize misspellings, enforce `MAX_VOCABULARY_ENTRIES = 300` on new inserts, accept optional `id`, `misspellings`, `source`, call `sync_ocr_custom_words()`).
  - Update `"save_ai_settings"` to normalize `settings.voice_typing_replacements`.
  - Add `"undo_auto_added_vocabulary"` (exact 12-space indent!).
- In `src-tauri/src/lib.rs`:
  - Handle `BacktextEvent::DictationWordAutoAdded { .. }`:
    - Route to BOTH `dictation` and `main` WebViews.
    - If `!controller_for_events.is_dictation_active_or_starting()`: bump `hud_gen`, size `dictation` window to compact toast pill (`360 x 56`), position bottom-center, `show_macos_hud_without_activating(&hud)`, and spawn a 5 000 ms hide timer guarded by `hud_gen` + `!is_dictation_active_or_starting()` (so any new dictation cancels the toast hide timer — *Review Focus #5*!).

- [ ] **Step 4: Run `src-tauri` tests and workspace clippy**

Run: `cargo test -p backtext-desktop && cargo clippy --workspace --all-targets -- -D warnings`
Expected: PASS with zero warnings.

- [ ] **Step 5: Commit**

```bash
git add src-tauri/
git commit -m "feat(controller): wire smart context, privacy gates, auto-add words watcher, HUD toast & meeting misspellings"
```

---

### Task 6: Frontend Types, Typed RPC Contract & Event Stream (`src/`)

**Files:**
- Modify: `src/types.ts:125-145,270-285,540-575`
- Modify: `src/lib/rpcContract.ts:35-45,335-350`
- Modify: `src/hooks/useBacktextEventStream.ts:240-310`
- Modify: `src/App.tsx:1370-1460`

**Interfaces:**
- Consumes: Rust RPC contract from Task 5 (`upsert_vocabulary`, `undo_auto_added_vocabulary`, `save_ai_settings`) and `dictation_word_auto_added` event payload.
- Produces:
  - TS types: `DictationStyle`, `DictationAppCategory`, `DictationAppStyles`, `DictationReplacement`, `DictationWordAutoAddedPayload`, extended `VocabularyEntry` (`misspellings?: string[]`, `source?: 'manual' | 'auto_dictation' | 'auto_jargon' | string`, `use_count?: number`, `last_used_at?: string | null`), extended `AiProviderSettings` (`voice_typing_smart_context?`, `voice_typing_auto_add_words?`, `voice_typing_app_styles?`, `voice_typing_replacements?`).
  - `rpcContract.ts` exact 1:1 parity (2-space indent) for `upsert_vocabulary` & `undo_auto_added_vocabulary`.
  - `App.tsx` threads `vocabulary`, `onUpsertVocabulary`, `onDeleteVocabulary` into `SettingsView` and updated `onAddVocabulary` signature (supporting optional `misspellings` & `id`) into `PersonalizationView`.

- [ ] **Step 1: Check `rpc_contract.test.ts` fails before updating `rpcContract.ts`**

Run: `npm test -- src/__tests__/rpc_contract.test.ts`
Expected: FAIL reporting `undo_auto_added_vocabulary` present in `rpc.rs` but missing in `rpcContract.ts`.

- [ ] **Step 2: Update `src/types.ts`, `src/lib/rpcContract.ts`, `src/hooks/useBacktextEventStream.ts`, and `src/App.tsx`**

- In `useBacktextEventStream.ts`: on `ev.event === 'dictation_word_auto_added'`, if `!document.hidden` call `void refreshBootstrap()` so `data.vocabulary` stays live in `SettingsView` and `PersonalizationView` (when hidden, `subscribeMainWindowShown` already refreshes when restored).
- In `App.tsx`: add unified helper `handleUpsertVocabulary(payload: { id?: string; term: string; phoneticHint?: string; category?: string; projectTag?: string; misspellings?: string[]; source?: string })` and pass `vocabulary={data.vocabulary}`, `onUpsertVocabulary={handleUpsertVocabulary}`, `onDeleteVocabulary={...}` to `SettingsView` (make them optional on `SettingsViewProps` so existing tests keep working without boilerplate!).

- [ ] **Step 3: Run RPC contract test & TypeScript typecheck**

Run: `npm test -- src/__tests__/rpc_contract.test.ts && npx tsc --noEmit`
Expected: PASS.

- [ ] **Step 4: Commit**

```bash
git add src/types.ts src/lib/rpcContract.ts src/hooks/useBacktextEventStream.ts src/App.tsx
git commit -m "feat(frontend): sync dictation styles, vocabulary & undo RPC contract and live refresh"
```

---

### Task 7: Frontend UI — `DictationStylesSection`, `PersonalizationView` Glossary & `DictationHud` Undo Pill

**Files:**
- Create: `src/components/DictationStylesSection.tsx`
- Modify: `src/views/SettingsView.tsx:2320-2355,3375-3390`
- Modify: `src/views/PersonalizationView.tsx:622-736`
- Modify: `src/components/DictationHud.tsx:90-245,350-450`
- Modify: `src/styles/app.css`
- Create: `src/__tests__/dictation_styles_and_vocabulary.test.tsx`
- Modify: `src/__tests__/dictation_hud_and_shortcuts.test.tsx`

**Interfaces:**
- Consumes: Task 6 TS types, `saveAiPatch`, `onUpsertVocabulary`, `onDeleteVocabulary`, `callRpc('undo_auto_added_vocabulary', ...)`, `dictation_word_auto_added` event.
- Produces:
  - `DictationStylesSection` rendered inside `SettingsView` 3rd sub-tab `#shortcuts-subtab-styles` (*Stile & Wörterbuch* / *Styles & Dictionary*):
    - Card 1: `#vt-smart-context-toggle`, `#vt-auto-add-words-toggle`.
    - Card 2 (`#vt-app-styles-card`): disabled overlay/muted rows + inline banner `#vt-enable-smart-context-inline` when Smart Context is off; 4 rows (`email`, `work_chat`, `personal_chat`, `other`) with `auto` / `formal` / `casual` / `very_casual` / `excited` segmented controls (`#vt-style-<cat>-<style>`), hover/select live bilingual preview (`#vt-style-preview-<cat>`), and Code/Terminal preservation note.
    - Card 3 (`#vt-dictionary-card`): `N / 300` count badge, search filter, quick Enter input (`#vt-dict-term-input`), toggle `#vt-dict-misspelling-mode-btn` (*Fehlkorrektur ergänzen* / *Correct a misspelling*) with `#vt-dict-wrong-input` → `#vt-dict-term-input`, client-side validation feedback (2–50 chars, max 6 words, max 300), list with misspelling chips, `Auto` pill for `source === 'auto_dictation'`, inline edit & delete.
    - Card 4 (`#vt-replacements-card`): `#vt-replacement-trigger-input` → `#vt-replacement-text-input` (textarea supporting multi-line snippets), add/edit/delete persisted via `saveAiPatch({ voice_typing_replacements })`.
  - `PersonalizationView`: displays misspelling chips and `Auto` badge on `custom_vocabulary` items + optional comma-separated misspelling input.
  - `DictationHud`: listens to `dictation_word_auto_added` and renders `#hud-auto-word-toast` with term label and `#hud-undo-auto-word-btn` across `minimal`, `radial`, and `detailed` modes; clicking Undo calls `callRpc('undo_auto_added_vocabulary', ...)` and dismisses the toast; receiving a new active `voice_typing_state_changed` immediately clears the toast (*Review Focus #5*).

- [ ] **Step 1: Write failing Vitest tests in `src/__tests__/dictation_styles_and_vocabulary.test.tsx` and `src/__tests__/dictation_hud_and_shortcuts.test.tsx`**

Tests to cover:
- Switching to `#shortcuts-subtab-styles` shows Smart Context & Auto-Add toggles (on by default), 4 App-Style rows, Dictionary, and Replacements.
- Turning Smart Context OFF grays out/disables the App-Style selectors and displays `#vt-enable-smart-context-inline`; clicking the inline button re-enables Smart Context.
- Hovering `#vt-style-personal_chat-very_casual` updates `#vt-style-preview-personal_chat` to the lowercase preview; clicking saves `voice_typing_app_styles.personal_chat = 'very_casual'`.
- Adding a dictionary term via Enter calls `onUpsertVocabulary`; toggling `#vt-dict-misspelling-mode-btn` submits `{ term: 'Tekto', misspellings: ['tech toe'] }`; invalid 1-char or 7-word term shows validation message without calling RPC.
- Adding & deleting a Replacement persists `voice_typing_replacements` via `save_ai_settings`.
- In `DictationHud`: emitting `dictation_word_auto_added` renders `#hud-auto-word-toast` with `"Siobhan"` in `minimal`, `radial`, and `detailed` modes; clicking `#hud-undo-auto-word-btn` invokes `undo_auto_added_vocabulary` with `{ entryId, term, addedMisspellingOnly }` and hides the toast; emitting active `voice_typing_state_changed` clears the toast and shows recording HUD.

- [ ] **Step 2: Run Vitest tests to verify failure**

Run: `npm test -- src/__tests__/dictation_styles_and_vocabulary.test.tsx`
Expected: FAIL (component & sub-tab do not exist yet).

- [ ] **Step 3: Implement `DictationStylesSection.tsx`, `SettingsView.tsx`, `PersonalizationView.tsx`, `DictationHud.tsx`, and `app.css`**

- Keep `DictationStylesSection.tsx` cleanly structured, bilingual (`de`/`en`), accessible (`role="radiogroup"`, `aria-checked`, `aria-live="polite"`), and styled solely with existing Warm Linen / Graphite Slate CSS variables in `src/styles/app.css`.
- In `DictationHud.tsx`: note that on `dictation_word_auto_added`, if `!state.active`, set `hudVisible = true` and `autoAddedToast = payload`; on `backtext://hud-hidden` or active `voice_typing_state_changed`, clear `autoAddedToast = null`.

- [ ] **Step 4: Run frontend lint, tests, and production build**

Run: `npm run lint && npm test && npm run build`
Expected: PASS (0 ESLint warnings, all Vitest suites green, `tsc --noEmit && vite build` clean).

- [ ] **Step 5: Commit**

```bash
git add src/components/DictationStylesSection.tsx src/views/SettingsView.tsx src/views/PersonalizationView.tsx src/components/DictationHud.tsx src/styles/app.css src/__tests__/
git commit -m "feat(ui): add Voice Typing styles, smart context, dictionary, replacements & HUD undo pill"
```

---

### Task 8: `AGENTS.md` Documentation & End-to-End Verification

**Files:**
- Modify: `AGENTS.md`

**Interfaces:**
- Consumes: Final implemented files from Tasks 1–7.
- Produces: Up-to-date `AGENTS.md` documenting Schema `v6`, `crates/backtext-core/src/dictation.rs`, Swift subcommands `observe-dictation-context` & `read-focused-text`, `undo_auto_added_vocabulary` RPC, `DictationWordAutoAdded` event, and `DictationStylesSection.tsx`.

- [ ] **Step 1: Update `AGENTS.md`**

Update repository table, Schema version (`LATEST_SCHEMA_VERSION = 6`), macOS sensor capabilities, and current feature overview to reflect all changes from Tasks 1–7 accurately.

- [ ] **Step 2: Run complete Rust, Frontend, and Git hygiene verification suite**

Run:
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
npm run lint
npm test
npm run build
git diff --check
```
Expected: ALL commands exit `0` with zero warnings and zero test failures.

- [ ] **Step 3: Audit Swift changes in `macos-sensor/Sources/main.swift` line-by-line**

Verify every new Swift function against macOS SDK APIs (no non-existent AppKit symbols, safe `AXValueGetValue(..., .cfRange, ...)`, safe `NSString` UTF-16 `rangeOfComposedCharacterSequence`, matching CLI case names with `macos.rs`).

- [ ] **Step 4: Commit documentation update**

```bash
git add AGENTS.md
git commit -m "docs(agents): document Voice Typing styles, smart context, schema v6 & auto-add words"
```
