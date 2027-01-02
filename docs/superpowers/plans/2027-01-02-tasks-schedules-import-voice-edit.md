# Manual Tasks, Scheduled Recipes, Media Import & Voice Editing Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let users create and edit tasks with real dates, run recipes on a schedule, transcribe audio/video files, and change selected text by voice.

**Architecture:** Each feature is a backend task plus a UI task. Decision logic (date resolution, due schedules, audio cutting, selection rules) lives in pure, unit-tested functions; controllers wire it to storage, sensors and the LLM router. New code goes into new files because the existing ones are large.

**Tech Stack:** Rust workspace, Tauri v2, Swift sensor, React 18 + TypeScript, Vitest.

**Spec:** `docs/superpowers/specs/2027-01-02-tasks-schedules-import-voice-edit-design.md`

## Global Constraints

- Every RPC in `src-tauri/src/controller/rpc.rs` (12 spaces before `"cmd" =>`) exists 1:1 in `src/lib/rpcContract.ts` (2 spaces before `cmd: {`). Never pass generics to `callRpc` outside `src/lib/ipc.ts`.
- No SQLite schema change; `LATEST_SCHEMA_VERSION` stays as it is. Another branch owns the next version.
- New fields on models that are synced (`ActionItem`, `ContextTask`, `Meeting`, `Recipe`, `DictationEntry`) need `#[serde(default, skip_serializing_if = …)]`.
- `swiftc` does not exist on Linux: keep Swift changes minimal and re-read them carefully.
- UI text is German and English (`language === 'de' ? … : …` or `i18n.ts`), short and without technical jargon. Colors only from `src/styles/tokens.css`; no font size below 11.5px; new styles go into a new file in `src/styles/`, not into `app.css`.
- Every new setting has a stable `id` and a row in `SETTINGS_SEARCH_INDEX`. Settings have no sub-tabs. Dialogs use `role="dialog"` and close with `Esc`.
- Hidden windows run no timers, no rAF loops and no endless animations.
- Do not touch: trash/undo for deletes, export, global search, retention, company logos (built in parallel on another branch).
- Each task updates the affected lines in `AGENTS.md` (sections 2 and 4). Do not bump the version. `CHANGELOG.md` is written in Task 8 only.
- Commit messages: conventional prefix, German or English subject.
- Two `backtext-ai` tests fail when the `claude` CLI is on `PATH`. Run cargo tests with `env PATH=/root/.cargo/bin:/usr/local/bin:/usr/bin:/bin`.

## Review Focus

1. Clicking into the day before/after DST or near midnight: dates must stay the local calendar day, never shift by one through UTC parsing. *(Task 2, Task 3)*
2. Mac wakes from sleep hours after a planned run, or the user edits a schedule to a time that just passed: exactly one catch-up run, or none. *(Task 3)*
3. Media files with silence only, with an odd sample count, or shorter than one second: a clear message, no endless loop, no panic. *(Task 5)*
4. The user clicks elsewhere or changes the selection while the LLM is working: nothing is overwritten. *(Task 7)*
5. Emoji and umlauts in the selection: no cut in the middle of a character; text arrives unchanged at the model. *(Task 7)*

---

### Task 1: Manual tasks, backend

**Files:**
- Create: `src-tauri/src/controller/tasks.rs` (register in `controller/mod.rs`), tests in the same file or `controller/tests.rs`
- Modify: `crates/backtext-storage/src/context_tasks.rs`, `src-tauri/src/controller/rpc.rs`, `src/lib/rpcContract.ts`

**Interfaces:**
- Produces RPCs:
  - `create_manual_task { task: string; dueDate?: string | null; owner?: string | null; projectTag?: string | null } -> ContextTask`
  - `edit_context_task { id: string; task: string; dueHint: string | null; owner: string; projectTag: string | null } -> ContextTask`
  - `edit_action_item { meetingId: string; actionId: string; task: string; dueHint: string | null; owner: string } -> MeetingDetail`
- Produces storage: `StorageEngine::edit_context_task(&self, id: &str, edit: &ContextTaskEdit) -> Result<Option<ContextTask>>` with `pub struct ContextTaskEdit { pub task: String, pub due_hint: Option<String>, pub owner: String, pub project_tag: Option<String> }`

- [ ] **Step 1: Failing tests.** Assert:
  - `create_manual_task` stores exactly the field values the spec lists, owner defaults to the profile display name, and the task is returned by `list_context_tasks(Some("accepted"), 50)` but not by `list_unnotified_context_tasks(0.0, 50)`.
  - Blank task and a 501-char task are errors; a 500-char task with umlauts is accepted (chars, not bytes).
  - `dueDate: "2027-02-30"` and `"Mittwoch"` are errors for `create_manual_task`; `"2027-02-28"` is stored as `due_hint`.
  - `edit_context_task` changes the four fields, keeps `status`, `completed_at`, `completion_source`, `evidence_quote`, `created_at` and the screenshot, and the memory index finds the new text and no longer the old one. Unknown id is an error at RPC level.
  - `edit_action_item` changes only the addressed item, keeps its completion fields, and publishes `MeetingActionItemUpdated`.
  - `purge_recent_context` keeps manual tasks.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** Publish `ContextTaskUpdated` / `MeetingActionItemUpdated` after each change. `edit_*` accept any `dueHint` text up to 120 chars (an untouched "Nächster Sync" comes back unchanged); empty becomes `None`. Editing text recomputes embedding and index entry.
- [ ] **Step 4: Tests, `cargo fmt --check`, clippy for touched crates, `npx vitest run src/__tests__/rpc_contract.test.ts`.**
- [ ] **Step 5: Update `AGENTS.md`, commit.**

### Task 2: Manual tasks, UI

**Files:**
- Create: `src/lib/dueDate.ts`, `src/components/TaskEditDialog.tsx`, `src/styles/task-edit.css`, `src/__tests__/task_editing.test.tsx`
- Modify: `src/lib/todayActions.ts`, `src/lib/tasksViewModel.ts`, `src/views/TasksView.tsx`, `src/views/TodayView.tsx`, `src/App.tsx`

**Interfaces:**
- Consumes: the three RPCs from Task 1.
- Produces in `dueDate.ts`:
  - `resolveDueDate(hint: string | null | undefined, now: Date, anchor?: Date | string | null): { date: Date; explicit: boolean } | null` (local midnight; `explicit` = the hint carries its own day and month)
  - `toIsoDay(date: Date): string` (local calendar day), `formatDueDate(date: Date, now: Date, lang: Language): string` ("Heute", "Morgen", "Gestern", else "Mi., 6. Jan.", plus the year if it differs)
  - `isOverdue(hint, now, anchor?): boolean` (explicit and before today)
- `UnifiedTaskItem` gains `dueDate: string | null` (ISO day) and `overdue: boolean`.

- [ ] **Step 1: Failing tests.**
  - `resolveDueDate('2027-01-06', now)` is local 6 Jan 2027, explicit; `'Mittwoch'` anchored to Fri 1 Jan 2027 is 6 Jan, not explicit; `'Nächster Sync'` is null; `'2027-02-30'` is null.
  - `toIsoDay(new Date(2027, 2, 28, 23, 30)) === '2027-03-28'` with `TZ=Europe/Berlin` and `TZ=America/Los_Angeles`.
  - `isOverdue('2026-12-31', 1 Jan 2027)` true; `isOverdue('Heute', now, last week)` false.
  - `filterTodayActionItems` includes an open item with past ISO date and still excludes last week's "Heute"; all existing `today_actions` tests stay green.
  - Open tasks sort by date, undated last; a completed task is never `overdue`.
  - Dialog: "Neue Aufgabe" opens it, Save is disabled while the text is blank, Save calls `create_manual_task` with an ISO day; editing a task with hint "Nächster Sync" and only changing the text sends `dueHint: 'Nächster Sync'`; clearing the date sends `null`; `Esc` closes.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** `evaluateActionDueForToday` keeps its signature and delegates date parsing to `resolveDueDate`. Use `<input type="date">`. An unresolvable hint is shown as text in the dialog with a remove button. Ids: `#new-task-btn`, `#task-edit-dialog`, `#task-edit-save`. The edit button sits in the task detail and in the row's hover actions. Manual tasks show the source label "Selbst angelegt" / "Added by you" and hide empty provenance blocks. Accepted manual tasks with a date today or overdue appear on Today like other accepted tasks.
- [ ] **Step 4: Vitest for touched files, `npm run lint`, `npx tsc --noEmit`.**
- [ ] **Step 5: Update `AGENTS.md`, commit.**

### Task 3: Recipe schedules, backend

**Files:**
- Create: `crates/backtext-core/src/recipe_schedule.rs`, `crates/backtext-storage/src/recipe_schedules.rs`, `src-tauri/src/controller/recipe_schedules.rs`
- Modify: `crates/backtext-storage/src/settings.rs` (`delete_recipe`), `src-tauri/src/daemon_loop.rs`, `rpc.rs`, `rpcContract.ts`, `src/types.ts`, `crates/backtext-core/src/events.rs`

**Interfaces:**
- Produces:
```rust
pub struct RecipeSchedule {
    pub id: String, pub recipe_id: String, pub time: String, pub weekdays: Vec<u8>, pub enabled: bool,
    pub created_at: DateTime<Utc>, pub last_run_at: Option<DateTime<Utc>>,
    pub last_status: Option<String>, // "ok" | "error" | "running"
    pub last_error: Option<String>, pub last_thread_id: Option<String>,
}
pub fn latest_planned_moment<Tz: TimeZone>(s: &RecipeSchedule, now: DateTime<Tz>) -> Option<DateTime<Tz>>;
pub fn is_schedule_due<Tz: TimeZone>(s: &RecipeSchedule, now: DateTime<Tz>) -> bool;
pub fn next_planned_moment<Tz: TimeZone>(s: &RecipeSchedule, now: DateTime<Tz>) -> Option<DateTime<Tz>>;
pub const SCHEDULE_CATCH_UP_HOURS: i64 = 4;
pub const MAX_RECIPE_SCHEDULES: usize = 20;
```
- RPCs: `list_recipe_schedules {} -> RecipeScheduleView[]`, `save_recipe_schedule { schedule: { id?: string; recipe_id: string; time: string; weekdays: number[]; enabled: boolean } } -> RecipeScheduleView[]`, `delete_recipe_schedule { id: string } -> RecipeScheduleView[]`, `run_recipe_schedule_now { id: string } -> { thread_id: string }`. `RecipeScheduleView` = `RecipeSchedule` + `next_run_at: string | null`.
- Event `RecipeScheduleUpdated { schedule_id: String }` after a run starts, ends or fails.

- [ ] **Step 1: Failing tests** (use `chrono_tz` only if already a dependency, otherwise `FixedOffset` plus a DST check through `chrono::Local` helpers that take `TimeZone`):
  - Mon–Fri 08:00: due Monday 08:00:10; not due 07:59; not due again after `last_run_at` = 08:00:05; due at 11:59 if missed; not due at 12:01; not due on Saturday.
  - Created at 09:00 for 08:00: not due until the next day. Changing the time through `save_recipe_schedule` resets `created_at`; toggling `enabled` off and on does as well; saving unchanged values does not.
  - Window across midnight: 23:30 planned, now 01:00 next day, is due even if that next day is not a selected weekday.
  - A planned local time that does not exist (spring DST gap) moves to the next valid minute and does not panic; an ambiguous time runs once.
  - Invalid time (`"24:00"`, `"8"`), empty weekdays, weekday 0 or 8, unknown recipe, single-meeting recipe, 21st schedule: errors.
  - `delete_recipe` removes its schedules. Corrupt JSON in `kv_settings` yields an empty list, not an error at start.
  - Controller: a due schedule runs once although the check runs twice; `last_run_at` is set before the run; a run error stores `last_status = "error"` and publishes a notification; a disabled schedule does not run; "run now" leaves `last_run_at` unchanged.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** Run through `run_chat_or_recipe_with_thread_streaming` with the recipe slug as explicit slug and input, and the thread id from the spec. A status `running` found at app start becomes `error` ("Durch Neustart unterbrochen"). Notification title = recipe name in the UI language, body = first 140 characters of the answer as plain text, `open_route = "chat:<thread id>"`.
- [ ] **Step 4: Tests, fmt, clippy, contract test.**
- [ ] **Step 5: Update `AGENTS.md`, commit.**

### Task 4: Recipe schedules, UI

**Files:**
- Create: `src/components/RecipeScheduleSection.tsx`, `src/styles/recipe-schedule.css`, `src/__tests__/recipe_schedules.test.tsx`
- Modify: `src/views/RecipesStudioView.tsx`, `src/hooks/useBacktextEventStream.ts`, `src/App.tsx`

**Interfaces:**
- Consumes: RPCs, `RecipeScheduleView`, event and route from Task 3.

- [ ] **Step 1: Failing tests.** Section shows for `multi_meeting` and `ambient_workspace`, and for `single_meeting` only the line "Nur für Recipes über mehrere Meetings oder den Arbeitskontext."; adding defaults to 08:00, Mon–Fri, enabled; the last selected weekday cannot be switched off; the next run is shown ("Nächster Lauf: Mo., 08:00"); an error is shown with its text; "Jetzt ausführen" calls `run_recipe_schedule_now` and is disabled while `running`; route `chat:schedule:abc:2027-01-04` opens this thread in the chat dock.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** Weekday toggles are buttons with `aria-pressed`; the switch uses the existing toggle style. One line says that scheduled runs use the AI model chosen for the chat. "Letztes Ergebnis öffnen" opens `last_thread_id`.
- [ ] **Step 4: Vitest for touched files, lint, tsc.**
- [ ] **Step 5: Update `AGENTS.md`, commit.**

### Task 5: Media import, backend

**Files:**
- Create: `crates/backtext-meeting/src/wav_chunks.rs`, `src-tauri/src/controller/media_import.rs`
- Modify: `macos-sensor/Sources/main.swift`, `crates/backtext-platform/src/{traits,macos,simulator}.rs`, `src-tauri/src/controller/{recording,rpc,mod}.rs`, `src-tauri/src/lib.rs` + `src-tauri/Cargo.toml` (`tauri-plugin-dialog`, used from Rust only), `crates/backtext-core/src/events.rs`, `rpcContract.ts`, `src/lib/ipc.ts`, `src/types.ts`, `.github/workflows/ci-and-macos-release.yml`

**Interfaces:**
- `PlatformSensors::convert_media_to_wav(&self, input: &Path, output: &Path) -> anyhow::Result<MediaConversion>` with `MediaConversion { duration_ms: u64 }`; default implementation copies a PCM16 WAV and otherwise fails with "Dieses Format wird hier nicht unterstützt."
- `wav_chunks::WavChunkReader::open(path: &Path, max_chunk_secs: u32) -> Result<Self>`, `Iterator<Item = Result<WavChunk>>`, `WavChunk { start_ms: u64, sample_rate: u32, samples: Vec<f32> }`; holds at most one chunk in memory.
- RPCs: `start_media_import { path: string } -> { meeting_id: string }`, `cancel_media_import {} -> { cancelled: boolean }`, `get_media_import {} -> MediaImportState | null`.
- Event `MediaImportProgress(MediaImportState)`; `MediaImportState { meeting_id, file_name, stage: "converting" | "transcribing" | "summarizing" | "done" | "error" | "cancelled", progress_pct: u8, error: Option<String> }`.
- Tauri command `pick_media_file() -> Option<String>`, wrapper `pickMediaFile()` in `ipc.ts` (null outside Tauri).

- [ ] **Step 1: Failing tests.**
  - Chunk reader: 150 s WAV gives chunks that add up to exactly all samples, each ≤ 60 s, `start_ms` contiguous; a 1 s pause at 55 s becomes the cut; 0.4 s file gives one chunk; header-only file gives none; an odd trailing byte is ignored; a WAV with a `LIST` chunk before `data` works; stereo is rejected.
  - Import of a WAV through a fake STT seam (add a small trait or closure only if no seam exists; check how `controller/tests.rs` fakes STT first): transcript `start_ms` values equal file positions, in order, for the second chunk as well; `capture_status` is unchanged; meeting fields match the spec; temp WAV is gone; source file is byte-identical.
  - Each refusal in the spec returns an error and creates no meeting. Import during `RecordingMeeting` is refused.
  - Cancel before the first line deletes the meeting; after the first line keeps it. An STT error does the same and reports `stage = "error"`.
  - A file without speech ends with an error "Keine Sprache in der Datei erkannt." and no meeting.
  - A summary error ends with `done`.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** Give `process_recorded_audio_pair` a timing argument (`Live` or `File { base_ms }`): `File` uses `base_ms` instead of wall-clock time and skips the active-window speaker hint. Extract diarization, transcript polish and summary from `stop_and_summarize_meeting_internal` into one function that both paths use, without the capture-status change. File audio goes through the system channel only. Before starting, check `stt_readiness_status`. In Swift, write the WAV header after the samples are known, stream buffer by buffer, and emit `{ok, duration_ms}` or `{ok: false, error}`.
- [ ] **Step 4: CI.** In the step that checks the sensor binary, create a short m4a with `say` and `afconvert`, run `convert-media`, and check with `afinfo` that the result is 16000 Hz, 1 channel; also run it on a text file and expect `"ok":false`.
- [ ] **Step 5: Tests, fmt, clippy, contract test, update `AGENTS.md`, commit.**

### Task 6: Media import, UI

**Files:**
- Create: `src/components/MediaImportButton.tsx`, `src/components/MediaImportProgress.tsx`, `src/styles/media-import.css`, `src/__tests__/media_import.test.tsx`
- Modify: `src/views/MeetingWorkspace.tsx` (list header only), `src/hooks/useBacktextEventStream.ts`, `src/App.tsx`

**Interfaces:**
- Consumes: RPCs, event, `pickMediaFile()` from Task 5.

- [ ] **Step 1: Failing tests.** Button `#import-media-btn` is hidden outside Tauri; choosing a file calls `start_media_import` and opens the meeting; closing the dialog without a file calls nothing; a refusal message from the backend is shown; progress shows stage and percent and "Abbrechen" calls `cancel_media_import`; after a page reload `get_media_import` restores the progress line; on `cancelled` or `error` with a deleted meeting the selection is cleared and the list refreshed.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** Icon button with `title` and `aria-label` "Audio- oder Videodatei importieren" in the list header, one progress line below it. The button is disabled while an import runs or a meeting is being recorded.
- [ ] **Step 4: Vitest for touched files, lint, tsc.**
- [ ] **Step 5: Update `AGENTS.md`, commit.**

### Task 7: Change selected text by voice

**Files:**
- Create: `src-tauri/src/controller/voice_edit.rs`, `crates/backtext-ai/src/voice_edit.rs`, `src/__tests__/voice_edit_setting.test.tsx`
- Modify: `macos-sensor/Sources/main.swift` (new subcommand `read-selection --pid <pid>`), `crates/backtext-platform/src/{traits,macos,simulator}.rs`, `src-tauri/src/controller/dictation.rs`, `crates/backtext-core/src/models.rs`, `src/types.ts`, `src/views/SettingsView.tsx`, `src/lib/settingsSearch.ts`, `src/lib/dictationContext.ts`

**Interfaces:**
- `PlatformSensors::read_selection(&self, pid: i32) -> anyhow::Result<Option<SelectionSnapshot>>` (default `Ok(None)`), `SelectionSnapshot { pid, app_bundle_id, app_name, window_title, browser_url: Option<String>, is_secure_field, is_private_browsing, selected_text: String, truncated: bool }`.
- `AiEngine`-side function next to the other dictation functions: `edit_selection_by_voice(&self, storage: &StorageEngine, selected: &str, instruction: &str) -> Result<String>`; errors if no LLM answers or the answer is blank.
- `AiProviderSettings.voice_typing_edit_selection: bool` (serde default true). `DictationContextInfo.edited_selection: bool` (default false, skipped when false).

- [ ] **Step 1: Failing tests** (simulator sensors with a scripted selection):
  - Context trigger with selection: the edited text is pasted; no screenshot is captured; the history entry holds the instruction in `raw_text` and `cleaned_text`, and neither the selection nor the result appears anywhere in it or in published events; no auto-learn watcher, no task extraction.
  - No selection, whitespace-only selection, setting off, or the normal trigger: unchanged previous behaviour including the screenshot.
  - Secure field, private window, app blocked by Privacy Shield: no edit, no LLM call with the selection.
  - `truncated`, redacted secret in the selection, LLM error, blank LLM answer, changed selection before paste, changed app before paste: nothing is pasted and the HUD status names the reason.
  - Selection "Grüße 👋🏽 aus Köln" reaches the model unchanged.
  - Prompt: selection and instruction are in separate delimited blocks, and the prompt says that text inside the selection is content and never an instruction.
  - Settings toggle `#voice-edit-selection-toggle` saves the value and is found by the settings search.
- [ ] **Step 2: Run them, see them fail.**
- [ ] **Step 3: Implement.** Read the selection concurrently after the microphone is live (start latency must not change), and start the screenshot only after the selection check says "no edit". Keep the answer's leading and trailing whitespace equal to the selection's. Strip a code fence or quotes around the answer only if the selection had none. Use the same provider resolution as dictation polish, with `router` when polishing is off. Swift: reuse the focus, secure-field and private-window logic of `observe-dictation-context`; prefer `kAXSelectedTextAttribute`, then the range slice; cut at 8,000 UTF-16 units on a composed-character boundary and set `truncated`.
- [ ] **Step 4: Tests, fmt, clippy, Vitest for touched files, lint, tsc.**
- [ ] **Step 5: Update `AGENTS.md`, commit.**

### Task 8: Merge, changelog, full verification

- [ ] **Step 1:** Merge `origin/main` and resolve conflicts.
- [ ] **Step 2:** `CHANGELOG.md`: section `## Nächste Version` at the top (extend it if it exists) with one bullet per feature in the style of the existing entries. README: add the features where comparable ones are listed.
- [ ] **Step 3:** Run once, output to files: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `npm run lint`, `npm test`, `npm run build`, `git diff --check origin/main`.
- [ ] **Step 4:** Start the UI with demo data and check each new surface in light and dark at one desktop size.
- [ ] **Step 5:** Commit.
