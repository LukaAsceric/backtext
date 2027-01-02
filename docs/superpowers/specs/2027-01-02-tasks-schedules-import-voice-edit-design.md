# Manual Tasks, Scheduled Recipes, Media Import & Voice Editing: Design

Requested by Luka on 2027-01-01 ("Alle"): the four items under "Danach ergänzen" in the v1.9.20 gap review. The four parts are independent of each other. None of them changes the SQLite schema.

## 1. Create and edit tasks by hand, with a real date

- **Create:** "Neue Aufgabe" on the Tasks page. Fields: text (required, 1–500 chars after trimming), due date (optional), owner (optional, default = the user), project (optional). Key `N` is not added; the button is enough.
- **Storage:** a manual task is a `ContextTask` with `status = "accepted"`, `source_kind = "manual"`, `extraction_mode = "manual"`, `direction = "self_commitment"`, `confidence = 1.0`, `source_app = "backtext"`, no evidence quote, and `notified_at` set at creation (the user must not be notified about their own entry).
- **Edit:** text, due date, owner and (context/manual tasks only) project, for manual tasks, accepted context tasks and meeting action items. Editing never changes status, provenance or completion data.
- **Dates:** a date the user picks is stored as `YYYY-MM-DD` in the existing `due_hint`. Extracted hints such as "Mittwoch" stay as they are until the user edits them. The UI resolves hints to a calendar date, anchored to the meeting start or the task creation date, and shows that date; unresolvable hints ("Nächster Sync") stay text. The edit form is prefilled with the resolved date. Saving without touching the date leaves an unresolvable hint unchanged.
- **Overdue:** an open task whose date is explicit (carries its own day and month) and in the past is marked "Überfällig" and is shown on Today. Relative hints from old meetings must not become overdue and must not reappear on Today (existing behaviour).
- **Sorting:** open tasks sort by date ascending, then undated ones in the previous order.

## 2. Recipes on a schedule

- A schedule = recipe, time of day (`HH:MM`, local time), weekdays (1 = Monday … 7 = Sunday, at least one), on/off. Limit 20 schedules.
- Only recipes with scope `multi_meeting` or `ambient_workspace` can be scheduled; single-meeting recipes need a chosen meeting.
- Stored as one JSON list in `kv_settings` under `recipe_schedules`. Not synced to the cloud replica.
- The background daemon checks every 30 s. A run is due when the latest planned moment is at most 4 h old (Mac was asleep) and newer than both `last_run_at` and `created_at`. Older missed runs are skipped. Changing time or weekdays resets the reference (`created_at`), so editing never triggers an immediate run for a moment that already passed.
- `last_run_at` is saved before the run starts: at most one run per planned moment, also after a crash.
- Each run writes to its own chat thread `schedule:<schedule id>:<YYYY-MM-DD>` and sends a macOS notification; clicking it opens this chat (`chat:<thread id>` route). A failed run stores the error, shows it at the schedule and sends a notification saying so.
- "Jetzt ausführen" runs a schedule immediately, without touching the planned runs.
- Runs never block the daemon loop, and the same schedule never runs twice at once.
- Deleting a recipe deletes its schedules.
- UI: section "Zeitplan" in the recipe detail of *Recipes & Templates*.

## 3. Transcribe audio and video files

- "Datei importieren" in the meeting list opens the native macOS file dialog. Formats: `mp3 m4a wav aac aif aiff caf flac mp4 m4v mov`.
- The sensor subcommand `convert-media --in <path> --out <wav>` extracts the audio track with `AVAssetReader` and writes 16 kHz mono PCM16. On non-macOS only PCM16 WAV input works (tests).
- The import creates a normal meeting: title = file name without extension, `detected_app = "Datei-Import"`, `started_at` = file modification time minus duration, `ended_at` = file modification time, status `completed`. It then runs the existing transcription, speaker separation and summary.
- The audio is cut into pieces of at most 60 s at the quietest point of the last 10 s. Transcript timestamps are positions in the file, not wall-clock time.
- Refused with a clear message: unsupported or unreadable file, no audio track, longer than 4 h, no speech recognition configured, another import running, a meeting being recorded.
- Progress is shown (stage and percent) and the import can be cancelled. Cancelling or failing before the first transcript line deletes the created meeting; afterwards the meeting and the lines so far stay.
- The import never changes `CaptureStatus`, never blocks auto-detection of a real meeting, never reads the active window for speaker names, and never modifies or copies the source file. The temporary WAV is deleted in every case.
- A summary failure (no LLM) keeps the transcript and is not an import failure.

## 4. Change selected text by voice

- Trigger: the existing second voice shortcut ("Diktat mit Bildschirmkontext", default `Alt+Shift+C`). If text is selected when it starts, the spoken words are an instruction for that text ("mach das kürzer", "auf Englisch"); the result replaces the selection. Without a selection, everything works as before. No new shortcut.
- Setting `voice_typing_edit_selection`, default on, next to this shortcut in *Einstellungen → Shortcuts*.
- If the spoken words are plainly replacement text and not an instruction, the model returns them cleaned up as the replacement. So dictating over a selection with this shortcut still works.
- Safety:
  - Password fields, private windows and everything Privacy Shield blocks: no editing. Behaves as before.
  - The selection is read completely (limit 8,000 UTF-16 units). If it is longer, nothing is changed and the HUD says so.
  - If the scrubber would redact something in the selection, nothing is changed and the HUD says so: otherwise placeholders would replace real text.
  - If no LLM answers, or the answer is empty, nothing is pasted. The instruction must never overwrite the selection.
  - Directly before pasting, the selection is read again. If it differs or the app changed, nothing is pasted.
- No screenshot is taken for an edit.
- History: the entry stores the spoken instruction only, never the selected or the resulting text, with `context.edited_selection = true`. No auto-learning and no task extraction from edits.
- HUD status while working: "Bearbeite Auswahl…"; afterwards "Auswahl geändert".
