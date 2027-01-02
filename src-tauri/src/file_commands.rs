//! Commands that need a native file dialog, the system print dialog or an app restart. They are
//! Tauri commands on purpose: the local HTTP bridge must not reach files or backups.
use crate::controller::{AppController, MEDIA_IMPORT_EXTENSIONS};
use backtext_core::CaptureStatus;
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

const BACKUP_EXTENSION: &str = "btbackup";

fn text_error(err: impl std::fmt::Display) -> String {
    format!("{err:#}")
}

/// Keeps a suggested name usable as a file name on macOS, Windows and in cloud folders.
fn clean_file_name(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '-',
            c if c.is_control() => ' ',
            c => c,
        })
        .take(120)
        .collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        "Meeting".into()
    } else {
        trimmed.into()
    }
}

/// Asks for an audio or video file to import. `None` when the user cancels.
#[tauri::command]
pub async fn pick_media_file(app: AppHandle) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter("Audio & Video", MEDIA_IMPORT_EXTENSIONS)
            .blocking_pick_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(text_error)?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(text_error)?
}

/// Asks where to save and writes the file. `None` when the user cancels.
#[tauri::command]
pub async fn save_markdown_file(
    app: AppHandle,
    title: String,
    content: String,
) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter("Markdown", &["md"])
            .set_file_name(format!("{}.md", clean_file_name(&title)))
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(text_error)?;
        std::fs::write(&path, content).map_err(text_error)?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(text_error)?
}

/// Opens the system print dialog, which also saves as PDF.
#[tauri::command]
pub fn print_window(window: WebviewWindow) -> Result<(), String> {
    window.print().map_err(text_error)
}

#[tauri::command]
pub async fn create_backup(
    app: AppHandle,
    controller: State<'_, AppController>,
    password: String,
) -> Result<Option<String>, String> {
    let storage = controller.storage.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let name = format!(
            "backtext-{}.{BACKUP_EXTENSION}",
            chrono::Local::now().format("%Y-%m-%d")
        );
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter("backtext", &[BACKUP_EXTENSION])
            .set_file_name(name)
            .blocking_save_file()
        else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(text_error)?;
        storage
            .create_backup(&path, &password)
            .map_err(text_error)?;
        Ok(Some(path.display().to_string()))
    })
    .await
    .map_err(text_error)?
}

/// Lets the user pick a backup, checks it and restarts into it. `false` when cancelled.
#[tauri::command]
pub async fn restore_backup(
    app: AppHandle,
    controller: State<'_, AppController>,
    password: String,
) -> Result<bool, String> {
    let ctrl = controller.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let ensure_not_recording = || {
            if matches!(
                ctrl.current_capture_status(),
                CaptureStatus::RecordingMeeting { .. }
            ) {
                return Err("Bitte zuerst die laufende Aufnahme beenden.".to_string());
            }
            Ok(())
        };
        ensure_not_recording()?;
        let Some(picked) = app
            .dialog()
            .file()
            .add_filter("backtext", &[BACKUP_EXTENSION])
            .blocking_pick_file()
        else {
            return Ok(false);
        };
        let path = picked.into_path().map_err(text_error)?;
        ensure_not_recording()?;
        ctrl.storage
            .stage_restore(&path, &password)
            .map_err(text_error)?;
        app.request_restart();
        Ok(true)
    })
    .await
    .map_err(text_error)?
}

#[cfg(test)]
mod tests {
    use super::clean_file_name;

    #[test]
    fn file_names_are_safe_but_keep_umlauts() {
        assert_eq!(
            clean_file_name("Q1/Q2: Planung für Köln?"),
            "Q1-Q2- Planung für Köln-"
        );
        assert_eq!(clean_file_name("../../.ssh"), "-..-.ssh");
        assert_eq!(clean_file_name(" \n "), "Meeting");
        assert_eq!(clean_file_name(&"ä".repeat(300)).chars().count(), 120);
    }
}
