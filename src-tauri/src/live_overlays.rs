//! Native side of the live answer help: two non-activating windows and their global shortcuts.
use crate::controller::{format_shortcut_display, AppController};
use crate::hud_geometry::{
    clamp_overlay_height, compute_live_overlay_placement, ASSIST_WIDTH, CHEAT_SHEET_WIDTH,
};
use crate::shortcut_engine::{canonical_conflict_key, plan_live_assist_shortcut};
use crate::ShortcutBindings;
use backtext_core::{BacktextEvent, CaptureStatus};
use tauri::{Emitter, Manager, State};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Shortcut, ShortcutState};

const ASSIST: &str = "assist";
const CHEAT_SHEET: &str = "cheatsheet";

/// The overlay window, created on first use so that it costs no memory outside of meetings.
fn ensure_window(app: &tauri::AppHandle, label: &str) -> Option<tauri::WebviewWindow> {
    if let Some(win) = app.get_webview_window(label) {
        return Some(win);
    }
    let config = app.config().app.windows.iter().find(|w| w.label == label)?;
    let win = match tauri::WebviewWindowBuilder::from_config(app, config).and_then(|b| b.build()) {
        Ok(win) => win,
        Err(err) => {
            tracing::warn!("Could not create overlay window '{label}': {err}");
            return None;
        }
    };
    // Since macOS 15.4 screen recorders may ignore this. The share check is the real guard.
    let _ = win.set_content_protected(true);
    let _ = win.set_focusable(false);
    let _ = win.set_always_on_top(true);
    #[cfg(target_os = "macos")]
    crate::configure_macos_nonactivating_hud(&win);
    Some(win)
}

fn is_visible(app: &tauri::AppHandle, label: &str) -> bool {
    app.get_webview_window(label)
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false)
}

fn set_visible(app: &tauri::AppHandle, label: &str, visible: bool) {
    if visible == is_visible(app, label) {
        return;
    }
    if !visible {
        if let Some(win) = app.get_webview_window(label) {
            let _ = win.hide();
        }
        return;
    }
    let Some(win) = ensure_window(app, label) else {
        return;
    };
    let scale = win.scale_factor().unwrap_or(1.0);
    let height = win
        .inner_size()
        .map(|s| s.to_logical::<f64>(scale).height)
        .unwrap_or(160.0);
    if let (Some(area), _, _) = crate::resolve_hud_target_area(&win, None) {
        let (x, y) = compute_live_overlay_placement(label == CHEAT_SHEET, area, height);
        let _ = win.set_position(tauri::LogicalPosition::new(x, y));
    }
    #[cfg(target_os = "macos")]
    crate::show_macos_hud_without_activating(&win);
    #[cfg(not(target_os = "macos"))]
    let _ = win.show();
}

/// Shows, hides and feeds the overlay windows. A hidden window only gets the closing event.
pub(crate) fn apply_event(app: &tauri::AppHandle, ev: &BacktextEvent) {
    let (label, visible) = match ev {
        BacktextEvent::LiveAssistUpdated(s) => (ASSIST, s.visible),
        BacktextEvent::CheatSheetOverlayUpdated(s) => (CHEAT_SHEET, s.visible),
        // Ready before the first key press, gone again after the meeting.
        BacktextEvent::CaptureStatusChanged(CaptureStatus::RecordingMeeting { .. }) => {
            for label in [ASSIST, CHEAT_SHEET] {
                ensure_window(app, label);
            }
            return;
        }
        BacktextEvent::CaptureStatusChanged(_) => {
            for label in [ASSIST, CHEAT_SHEET] {
                if !is_visible(app, label) {
                    if let Some(win) = app.get_webview_window(label) {
                        let _ = win.destroy();
                    }
                }
            }
            return;
        }
        _ => return,
    };
    if visible || is_visible(app, label) {
        let _ = app.emit_to(label, "backtext://event", ev);
    }
    set_visible(app, label, visible);
    if label == ASSIST {
        if let Some(bindings) = app.try_state::<ShortcutBindings>() {
            sync_escape(app, &bindings);
        }
    }
}

pub(crate) fn resync(app: &tauri::AppHandle) {
    let Some(ctrl) = app.try_state::<AppController>() else {
        return;
    };
    let (answer, sheet) = ctrl.live_assist_state();
    apply_event(app, &BacktextEvent::LiveAssistUpdated(Box::new(answer)));
    apply_event(
        app,
        &BacktextEvent::CheatSheetOverlayUpdated(Box::new(sheet)),
    );
}

/// Escape closes the answer card. It is only taken from other apps while the card is visible.
pub(crate) fn set_escape(app: &tauri::AppHandle, bindings: &ShortcutBindings, enable: bool) {
    let gs = app.global_shortcut();
    let mut slot = bindings.live_assist_escape.lock();
    if enable && slot.is_none() {
        let esc = Shortcut::new(None, Code::Escape);
        if gs.register(esc).is_ok() {
            *slot = Some(esc);
        }
    } else if !enable {
        if let Some(esc) = slot.take() {
            let _ = gs.unregister(esc);
        }
    }
}

pub(crate) fn sync_escape(app: &tauri::AppHandle, bindings: &ShortcutBindings) {
    let visible = app
        .try_state::<AppController>()
        .is_some_and(|c| c.live_assist_state().0.visible);
    let dictating = bindings.dictation_escape.lock().is_some();
    set_escape(app, bindings, visible && !dictating);
}

pub(crate) fn forget_bindings(bindings: &ShortcutBindings) {
    *bindings.live_assist.lock() = None;
    *bindings.cheat_sheet.lock() = None;
    *bindings.live_assist_escape.lock() = None;
}

/// Registers both shortcuts again. A problem here must never affect hover or dictation.
pub(crate) fn bind_shortcuts(app: &tauri::AppHandle, bindings: &ShortcutBindings) {
    let Some(ctrl) = app.try_state::<AppController>() else {
        return;
    };
    let settings = ctrl.storage.get_live_assist_settings().unwrap_or_default();
    for (spec, slot) in [
        (&settings.shortcut, &bindings.live_assist),
        (&settings.cheat_sheet_shortcut, &bindings.cheat_sheet),
    ] {
        match plan_live_assist_shortcut(spec, &[]) {
            Ok(Some(sc)) => match app.global_shortcut().register(sc) {
                Ok(()) => *slot.lock() = Some(sc),
                Err(e) => tracing::warn!("Could not register live assist shortcut '{spec}': {e}"),
            },
            Ok(None) => {}
            Err(e) => tracing::warn!("Invalid live assist shortcut '{spec}': {e}"),
        }
    }
    sync_escape(app, bindings);
}

/// Refuses a hover or dictation shortcut that the live answer help already uses.
pub(crate) fn ensure_not_used(app: &tauri::AppHandle, specs: &[&str]) -> Result<(), String> {
    let Some(ctrl) = app.try_state::<AppController>() else {
        return Ok(());
    };
    let settings = ctrl.storage.get_live_assist_settings().unwrap_or_default();
    for (own, name) in [
        (&settings.shortcut, "die Antworthilfe"),
        (&settings.cheat_sheet_shortcut, "den Spickzettel"),
    ] {
        let Some(key) = canonical_conflict_key(own) else {
            continue;
        };
        if specs
            .iter()
            .any(|s| canonical_conflict_key(s).as_ref() == Some(&key))
        {
            return Err(format!("Dieser Shortcut ist bereits für {name} belegt."));
        }
    }
    Ok(())
}

/// Returns true when the shortcut belongs to the live answer help.
pub(crate) fn handle_shortcut(
    app: &tauri::AppHandle,
    shortcut: &Shortcut,
    state: ShortcutState,
) -> bool {
    let Some(bindings) = app.try_state::<ShortcutBindings>() else {
        return false;
    };
    let is = |slot: &parking_lot::Mutex<Option<Shortcut>>| slot.lock().as_ref() == Some(shortcut);
    let answer = is(&bindings.live_assist);
    let sheet = is(&bindings.cheat_sheet);
    let escape = is(&bindings.live_assist_escape);
    if !(answer || sheet || escape) {
        return false;
    }
    if state == ShortcutState::Pressed {
        if let Some(ctrl) = app.try_state::<AppController>() {
            let ctrl = ctrl.inner().clone();
            // The controller spawns tasks and needs the async runtime around it.
            tauri::async_runtime::spawn(async move {
                if answer {
                    ctrl.start_live_assist(false);
                } else if sheet {
                    ctrl.toggle_cheat_sheet_overlay(None);
                } else {
                    ctrl.close_live_answer();
                }
            });
        }
    }
    true
}

/// Changes one shortcut (`answer` or `cheat_sheet`). An empty value removes it.
#[tauri::command]
pub(crate) fn set_live_assist_shortcut(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
    slot: String,
    shortcut: String,
) -> Result<String, String> {
    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    let result = save_shortcut(&controller, &slot, shortcut.trim());
    // Recording a shortcut switched all of them off, so bind everything again in any case.
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    let _ = crate::rebind_global_shortcuts(
        &app,
        &bindings,
        &ai.hover_shortcut,
        &ai.voice_typing_shortcut,
        &ai.voice_typing_context_shortcut,
        ai.voice_typing_enabled,
        &ai.voice_typing_trigger_mode,
        None,
    );
    let previous = result?;
    let bound = if slot == "answer" {
        bindings.live_assist.lock().is_some()
    } else {
        bindings.cheat_sheet.lock().is_some()
    };
    if !shortcut.trim().is_empty() && !bound {
        let _ = controller.storage.save_live_assist_settings(&previous);
        bind_missing(&app, &bindings);
        return Err("Der Shortcut ist schon durch macOS oder eine andere App belegt.".into());
    }
    Ok(format_shortcut_display(shortcut.trim()))
}

fn bind_missing(app: &tauri::AppHandle, bindings: &ShortcutBindings) {
    for slot in [&bindings.live_assist, &bindings.cheat_sheet] {
        if let Some(sc) = slot.lock().take() {
            let _ = app.global_shortcut().unregister(sc);
        }
    }
    bind_shortcuts(app, bindings);
}

/// Checks and stores the shortcut. Returns the settings from before.
fn save_shortcut(
    controller: &AppController,
    slot: &str,
    spec: &str,
) -> Result<backtext_core::LiveAssistSettings, String> {
    let previous = controller
        .storage
        .get_live_assist_settings()
        .map_err(|e| e.to_string())?;
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    let mut next = previous.clone();
    let other = match slot {
        "answer" => {
            next.shortcut = spec.to_string();
            (previous.cheat_sheet_shortcut.as_str(), "den Spickzettel")
        }
        "cheat_sheet" => {
            next.cheat_sheet_shortcut = spec.to_string();
            (previous.shortcut.as_str(), "die Antworthilfe")
        }
        _ => return Err("Unbekannter Shortcut.".into()),
    };
    plan_live_assist_shortcut(
        spec,
        &[
            other,
            (&ai.hover_shortcut, "den Hover-Assistenten"),
            (&ai.voice_typing_shortcut, "Voice Typing"),
            (&ai.voice_typing_context_shortcut, "Diktat mit Kontext"),
        ],
    )?;
    controller
        .storage
        .save_live_assist_settings(&next)
        .map_err(|e| e.to_string())?;
    Ok(previous)
}

/// Fits an overlay window to its content. The answer card grows down, the cheat sheet grows up.
#[tauri::command]
pub(crate) fn set_overlay_height(window: tauri::WebviewWindow, height: f64) -> Result<(), String> {
    let (width, grows_up) = match window.label() {
        ASSIST => (ASSIST_WIDTH, false),
        CHEAT_SHEET => (CHEAT_SHEET_WIDTH, true),
        _ => return Err("Nur für Overlay-Fenster.".into()),
    };
    let height = clamp_overlay_height(height);
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let pos = window
        .outer_position()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    let old = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    if (old.height - height).abs() < 1.0 {
        return Ok(());
    }
    let y = if grows_up {
        pos.y + old.height - height
    } else {
        pos.y
    };
    window
        .set_size(tauri::LogicalSize::new(width, height))
        .map_err(|e| e.to_string())?;
    window
        .set_position(tauri::LogicalPosition::new(pos.x, y))
        .map_err(|e| e.to_string())
}
