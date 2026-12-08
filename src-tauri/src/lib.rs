pub mod controller;
pub mod daemon_loop;
pub mod http_server;
pub mod privacy_shield;
pub mod updater;

#[cfg(test)]
mod scheduled_meeting_matching_tests;

use backtext_core::BacktextEvent;
use controller::{
    format_shortcut_display, is_modifier_only_shortcut, is_valid_modifier_only_shortcut,
    normalize_voice_typing_trigger_mode, AppController,
};
use serde_json::Value;
use std::path::PathBuf;
use std::process::Stdio;
use std::str::FromStr;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    Emitter, Manager, State,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartManagerExt};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use tauri_plugin_notification::NotificationExt;
use tokio::io::{AsyncBufReadExt, BufReader};

#[tauri::command]
async fn backtext_rpc(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
    cmd: String,
    args: Value,
) -> Result<Value, String> {
    let result = controller
        .dispatch_rpc(&cmd, args)
        .await
        .map_err(|e| e.to_string())?;

    if cmd == "bootstrap" {
        if let Some(ax_granted) = result
            .pointer("/permissions/accessibility_granted")
            .and_then(|v| v.as_bool())
        {
            let mut guard = bindings.last_ax_granted.lock();
            if guard.is_none() {
                *guard = Some(ax_granted);
            }
        }
    } else if cmd == "check_permissions" || cmd == "request_permission" {
        if let Some(ax_granted) = result
            .get("accessibility_granted")
            .and_then(|v| v.as_bool())
        {
            let prev = {
                let mut guard = bindings.last_ax_granted.lock();
                (*guard).replace(ax_granted)
            };
            let is_recording = bindings.recorder_task.lock().is_some();
            let transitioned_to_granted = ax_granted
                && !is_recording
                && (prev == Some(false) || (prev.is_none() && cmd == "request_permission"));
            if transitioned_to_granted {
                let ai = controller.storage.get_ai_settings().unwrap_or_default();
                let _ = rebind_global_shortcuts(
                    &app,
                    &bindings,
                    &ai.hover_shortcut,
                    &ai.voice_typing_shortcut,
                    ai.voice_typing_enabled,
                    &ai.voice_typing_trigger_mode,
                );
            }
        }
    }

    Ok(result)
}

#[tauri::command]
fn toggle_hover_overlay(app: tauri::AppHandle) -> Result<bool, String> {
    if let Some(win) = app.get_webview_window("hover") {
        let visible = win.is_visible().unwrap_or(false);
        if visible {
            win.hide().map_err(|e| e.to_string())?;
            Ok(false)
        } else {
            // Keep Hover window invisible to screen-sharing capture (NSWindowSharingNone on macOS)
            let _ = win.set_content_protected(true);
            win.center().ok();
            win.show().map_err(|e| e.to_string())?;
            win.set_focus().ok();
            let _ = win.emit("backtext://hover-shown", ());
            Ok(true)
        }
    } else {
        Ok(false)
    }
}

#[tauri::command]
fn hide_hover_overlay(app: tauri::AppHandle) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("hover") {
        win.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

#[tauri::command]
fn set_autostart_enabled(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    enabled: bool,
) -> Result<bool, String> {
    let autolaunch = app.autolaunch();
    if enabled {
        autolaunch.enable().map_err(|e| e.to_string())?;
    } else {
        autolaunch.disable().map_err(|e| e.to_string())?;
    }
    let active = autolaunch.is_enabled().unwrap_or(enabled);
    controller.update_telemetry(|t| t.autostart_enabled = active);
    Ok(active)
}

/// Configures the floating Dictation HUD on macOS so that clicking polish pills or action buttons
/// inside the HUD NEVER activates `backtext` or pulls the main window in front of the user's
/// active target app (Word, Safari, Slack, Cursor, etc.).
#[cfg(target_os = "macos")]
fn configure_macos_nonactivating_hud(win: &tauri::WebviewWindow) {
    let win_for_main = win.clone();
    let _ = win.run_on_main_thread(move || {
        if let Ok(ptr) = win_for_main.ns_window() {
            if ptr.is_null() {
                return;
            }
            let ns_win = ptr.cast::<objc2::runtime::AnyObject>();
            unsafe {
                // Set WindowServer's kCGSPreventsActivationTagBit via AppKit's
                // -[NSWindow _setPreventsActivation:YES] (the same internal mechanism
                // NSPanel uses in _panelInitCommonCode), without altering TaoWindow's class/ivars.
                let prevents_sel = objc2::sel!(_setPreventsActivation:);
                let responds_prevents: bool =
                    objc2::msg_send![ns_win, respondsToSelector: prevents_sel];
                if responds_prevents {
                    let _: () = objc2::msg_send![ns_win, _setPreventsActivation: true];
                }

                // Float across all Spaces and over full-screen apps without cycling via Cmd+Tab
                // or hiding when backtext is inactive:
                // CanJoinAllSpaces (1 << 0) | Stationary (1 << 4)
                // | IgnoresCycle (1 << 6) | FullScreenAuxiliary (1 << 8)
                let current_behavior: usize = objc2::msg_send![ns_win, collectionBehavior];
                let full_screen_primary: usize = 1 << 7;
                let desired_behavior: usize = (current_behavior & !full_screen_primary)
                    | (1 << 0)
                    | (1 << 4)
                    | (1 << 6)
                    | (1 << 8);
                let _: () = objc2::msg_send![ns_win, setCollectionBehavior: desired_behavior];

                // NSStatusWindowLevel = 25 (floats above regular & full-screen windows)
                let _: () = objc2::msg_send![ns_win, setLevel: 25isize];
                let _: () = objc2::msg_send![ns_win, setHidesOnDeactivate: false];
            }
        }
    });
}

/// Orders the floating Dictation HUD to the front on macOS via `orderFrontRegardless` without
/// activating `backtext` or disturbing the frontmost application's text cursor.
#[cfg(target_os = "macos")]
fn show_macos_hud_without_activating(win: &tauri::WebviewWindow) {
    let win_for_main = win.clone();
    let _ = win.run_on_main_thread(move || {
        if let Ok(ptr) = win_for_main.ns_window() {
            if ptr.is_null() {
                return;
            }
            let ns_win = ptr.cast::<objc2::runtime::AnyObject>();
            unsafe {
                let prevents_sel = objc2::sel!(_setPreventsActivation:);
                let responds_prevents: bool =
                    objc2::msg_send![ns_win, respondsToSelector: prevents_sel];
                if responds_prevents {
                    let _: () = objc2::msg_send![ns_win, _setPreventsActivation: true];
                }
                let _: () = objc2::msg_send![ns_win, setLevel: 25isize];
                let _: () = objc2::msg_send![ns_win, setHidesOnDeactivate: false];
                let _: () = objc2::msg_send![ns_win, orderFrontRegardless];
            }
        }
    });
}

#[derive(Default)]
struct ShortcutBindings {
    hover: parking_lot::Mutex<Option<Shortcut>>,
    voice_typing: parking_lot::Mutex<Option<Shortcut>>,
    voice_typing_trigger_mode: parking_lot::Mutex<String>,
    dictation_enter: parking_lot::Mutex<Option<Shortcut>>,
    dictation_escape: parking_lot::Mutex<Option<Shortcut>>,
    modifier_watcher_task: parking_lot::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    recorder_task: parking_lot::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    last_ax_granted: parking_lot::Mutex<Option<bool>>,
}

fn detect_macos_sensor_binary_for_hotkeys() -> Option<PathBuf> {
    if let Ok(explicit) = std::env::var("BACKTEXT_MACOS_SENSOR_BIN") {
        let p = PathBuf::from(explicit);
        if p.exists() {
            return Some(p);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join("backtext-macos-sensor");
            if bundled.exists() {
                return Some(bundled);
            }
        }
    }
    let fallback = PathBuf::from("/Applications/backtext.app/Contents/MacOS/backtext-macos-sensor");
    if fallback.exists() {
        return Some(fallback);
    }
    None
}

/// Starts or stops the lightweight native `backtext-macos-sensor watch-hotkey` process whenever
/// either Hover or Voice Typing uses a modifier-only / double-tap trigger (`DoubleTap:Option`,
/// `Modifier:Option`, `Modifier:Fn`, etc.). Dropping/aborting the task closes stdin & kills child.
fn sync_modifier_hotkey_watcher(
    app: &tauri::AppHandle,
    bindings: &ShortcutBindings,
    hover_mod_spec: Option<&str>,
    vt_mod_spec: Option<&str>,
    vt_trigger_mode: &str,
) {
    if let Some(old) = bindings.modifier_watcher_task.lock().take() {
        old.abort();
    }
    if hover_mod_spec.is_none() && vt_mod_spec.is_none() {
        return;
    }
    let Some(sensor_bin) = detect_macos_sensor_binary_for_hotkeys() else {
        tracing::warn!("Modifier hotkey requested, but backtext-macos-sensor binary not found");
        return;
    };

    let hover_arg = hover_mod_spec.unwrap_or("none").to_string();
    let voice_arg = vt_mod_spec.unwrap_or("none").to_string();
    let mode_arg = normalize_voice_typing_trigger_mode(vt_trigger_mode).to_string();
    let app_handle = app.clone();

    let handle = tauri::async_runtime::spawn(async move {
        let mut child = match tokio::process::Command::new(&sensor_bin)
            .args([
                "watch-hotkey",
                "--hover",
                &hover_arg,
                "--voice",
                &voice_arg,
                "--voice-mode",
                &mode_arg,
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        {
            Ok(c) => c,
            Err(err) => {
                tracing::warn!("Failed to spawn backtext-macos-sensor watch-hotkey: {err}");
                return;
            }
        };

        // Hold stdin open until this task is aborted (closing stdin exits the Swift helper cleanly)
        let _keep_stdin = child.stdin.take();
        let Some(stdout) = child.stdout.take() else {
            let _ = child.kill().await;
            return;
        };
        let mut lines = BufReader::new(stdout).lines();

        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(v) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            let ev = v.get("event").and_then(|s| s.as_str()).unwrap_or("");
            match ev {
                "hover_toggle" => {
                    let _ = toggle_hover_overlay(app_handle.clone());
                }
                "voice_toggle" => {
                    if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                        let ctrl = ctrl_state.inner().clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = ctrl.toggle_voice_typing("system").await {
                                tracing::warn!("Modifier voice toggle failed: {err}");
                            }
                        });
                    }
                }
                "voice_down" => {
                    if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                        let ctrl = ctrl_state.inner().clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = ctrl.start_voice_typing_hold("system").await {
                                tracing::warn!("Modifier voice hold start failed: {err}");
                            }
                        });
                    }
                }
                "voice_up" => {
                    if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                        let ctrl = ctrl_state.inner().clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(err) = ctrl.finish_voice_typing_hold().await {
                                tracing::warn!("Modifier voice hold finish failed: {err}");
                            }
                        });
                    }
                }
                _ => {}
            }
        }
        let _ = child.kill().await;
    });

    *bindings.modifier_watcher_task.lock() = Some(handle);
}

/// Temporarily binds global `Enter` (finish & paste) and `Escape` (cancel) ONLY while
/// system-wide Voice Typing is actively listening (because the floating HUD is non-activating
/// so keyboard focus stays in Word/Safari/etc.). Immediately unregisters both when dictation stops.
fn set_dictation_action_shortcuts(app: &tauri::AppHandle, enable: bool) {
    let Some(bindings) = app.try_state::<ShortcutBindings>() else {
        return;
    };
    let gs = app.global_shortcut();
    if enable {
        let enter_sc = Shortcut::new(None, Code::Enter);
        let esc_sc = Shortcut::new(None, Code::Escape);
        let mut enter_guard = bindings.dictation_enter.lock();
        if enter_guard.is_none() && gs.register(enter_sc).is_ok() {
            *enter_guard = Some(enter_sc);
        }
        let mut esc_guard = bindings.dictation_escape.lock();
        if esc_guard.is_none() && gs.register(esc_sc).is_ok() {
            *esc_guard = Some(esc_sc);
        }
    } else {
        if let Some(sc) = bindings.dictation_enter.lock().take() {
            let _ = gs.unregister(sc);
        }
        if let Some(sc) = bindings.dictation_escape.lock().take() {
            let _ = gs.unregister(sc);
        }
    }
}

fn rebind_global_shortcuts(
    app: &tauri::AppHandle,
    bindings: &ShortcutBindings,
    hover_spec: &str,
    vt_spec: &str,
    vt_enabled: bool,
    vt_trigger_mode: &str,
) -> Result<(), String> {
    let hover_trimmed = hover_spec.trim();
    let vt_trimmed = vt_spec.trim();
    let mode_norm = normalize_voice_typing_trigger_mode(vt_trigger_mode);

    let (hover_sc, hover_mod) = if is_modifier_only_shortcut(hover_trimmed) {
        if !is_valid_modifier_only_shortcut(hover_trimmed) {
            return Err(format!("Ungültiger Modifier-Shortcut '{hover_trimmed}'"));
        }
        (None, Some(hover_trimmed))
    } else {
        let sc = Shortcut::from_str(hover_trimmed)
            .map_err(|e| format!("Ungültiges Hover-Shortcut-Format '{hover_spec}': {e}"))?;
        (Some(sc), None)
    };

    let (vt_sc, vt_mod) = if vt_enabled && !vt_trimmed.is_empty() {
        if is_modifier_only_shortcut(vt_trimmed) {
            if !is_valid_modifier_only_shortcut(vt_trimmed) {
                return Err(format!("Ungültiger Voice-Typing-Modifier '{vt_trimmed}'"));
            }
            (None, Some(vt_trimmed))
        } else {
            let sc = Shortcut::from_str(vt_trimmed)
                .map_err(|e| format!("Ungültiges Voice-Typing-Shortcut-Format '{vt_spec}': {e}"))?;
            (Some(sc), None)
        }
    } else {
        (None, None)
    };

    let gs = app.global_shortcut();
    *bindings.dictation_enter.lock() = None;
    *bindings.dictation_escape.lock() = None;
    let _ = gs.unregister_all();

    if let Some(hsc) = hover_sc {
        gs.register(hsc).map_err(|e| {
            format!(
                "Shortcut '{hover_spec}' konnte nicht registriert werden (evtl. bereits durch macOS oder eine andere App belegt): {e}"
            )
        })?;
        *bindings.hover.lock() = Some(hsc);
    } else {
        *bindings.hover.lock() = None;
    }

    if let Some(vt) = vt_sc {
        if Some(vt) != hover_sc {
            if let Err(err) = gs.register(vt) {
                tracing::warn!("Could not register voice typing shortcut '{vt_spec}': {err}");
                *bindings.voice_typing.lock() = None;
                return Err(format!(
                    "Voice-Typing-Shortcut '{vt_spec}' konnte nicht registriert werden: {err}"
                ));
            }
            *bindings.voice_typing.lock() = Some(vt);
        } else {
            *bindings.voice_typing.lock() = None;
        }
    } else {
        *bindings.voice_typing.lock() = None;
    }

    *bindings.voice_typing_trigger_mode.lock() = mode_norm.to_string();
    sync_modifier_hotkey_watcher(app, bindings, hover_mod, vt_mod, mode_norm);
    Ok(())
}

#[tauri::command]
fn set_global_shortcut(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
    shortcut: String,
) -> Result<String, String> {
    let trimmed = shortcut.trim();
    if trimmed.is_empty() {
        return Err("Shortcut darf nicht leer sein.".into());
    }
    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    rebind_global_shortcuts(
        &app,
        &bindings,
        trimmed,
        &ai.voice_typing_shortcut,
        ai.voice_typing_enabled,
        &ai.voice_typing_trigger_mode,
    )?;

    if let Ok(mut ai_mut) = controller.storage.get_ai_settings() {
        ai_mut.hover_shortcut = trimmed.to_string();
        let _ = controller.storage.save_ai_settings(&ai_mut);
    }
    let display = format_shortcut_display(trimmed);
    let tel = controller.update_telemetry(|t| t.global_shortcut = display.clone());
    controller
        .events
        .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
    Ok(display)
}

#[tauri::command]
fn set_voice_typing_shortcut(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
    shortcut: String,
) -> Result<String, String> {
    let trimmed = shortcut.trim();
    if trimmed.is_empty() {
        return Err("Shortcut darf nicht leer sein.".into());
    }
    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    rebind_global_shortcuts(
        &app,
        &bindings,
        &ai.hover_shortcut,
        trimmed,
        true,
        &ai.voice_typing_trigger_mode,
    )?;

    if let Ok(mut ai_mut) = controller.storage.get_ai_settings() {
        ai_mut.voice_typing_shortcut = trimmed.to_string();
        ai_mut.voice_typing_enabled = true;
        let _ = controller.storage.save_ai_settings(&ai_mut);
    }
    let display = format_shortcut_display(trimmed);
    let tel = controller.update_telemetry(|t| t.voice_typing_shortcut = display.clone());
    controller
        .events
        .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
    Ok(display)
}

#[cfg(target_os = "macos")]
mod macos_modifier_poll {
    const K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE: i32 = 0;
    const MASK_SHIFT: u64 = 0x0002_0000;
    const MASK_CONTROL: u64 = 0x0004_0000;
    const MASK_OPTION: u64 = 0x0008_0000;
    const MASK_COMMAND: u64 = 0x0010_0000;
    const MASK_FN: u64 = 0x0080_0000;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state_id: i32) -> u64;
    }

    #[derive(Clone, Copy, PartialEq, Eq, serde::Serialize)]
    pub struct ModifierSnapshot {
        pub fn_key: bool,
        pub option: bool,
        pub command: bool,
        pub control: bool,
        pub shift: bool,
    }

    pub fn poll_flags() -> ModifierSnapshot {
        // SAFETY: `CGEventSourceFlagsState` reads the combined Quartz session modifier
        // bitmask as a pure value query without pointers or mutable shared state.
        let flags =
            unsafe { CGEventSourceFlagsState(K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE) };
        ModifierSnapshot {
            fn_key: (flags & MASK_FN) != 0,
            option: (flags & MASK_OPTION) != 0,
            command: (flags & MASK_COMMAND) != 0,
            control: (flags & MASK_CONTROL) != 0,
            shift: (flags & MASK_SHIFT) != 0,
        }
    }
}

#[tauri::command]
fn start_shortcut_recording(
    app: tauri::AppHandle,
    bindings: State<'_, ShortcutBindings>,
) -> Result<(), String> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    if let Some(handle) = bindings.modifier_watcher_task.lock().take() {
        handle.abort();
    }
    if let Some(prev) = bindings.hover.lock().take() {
        let _ = app.global_shortcut().unregister(prev);
    }
    if let Some(prev) = bindings.voice_typing.lock().take() {
        let _ = app.global_shortcut().unregister(prev);
    }

    #[cfg(target_os = "macos")]
    {
        let app_clone = app.clone();
        let task = tauri::async_runtime::spawn(async move {
            let mut prev = macos_modifier_poll::poll_flags();
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(12)).await;
                let next = macos_modifier_poll::poll_flags();
                if next != prev {
                    prev = next;
                    let _ = tauri::Emitter::emit(&app_clone, "shortcut-recorder-modifiers", next);
                }
            }
        });
        *bindings.recorder_task.lock() = Some(task);
    }

    Ok(())
}

#[tauri::command]
fn stop_shortcut_recording(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
) -> Result<(), String> {
    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    rebind_global_shortcuts(
        &app,
        &bindings,
        &ai.hover_shortcut,
        &ai.voice_typing_shortcut,
        ai.voice_typing_enabled,
        &ai.voice_typing_trigger_mode,
    )
}

#[tauri::command]
fn set_voice_typing_trigger_mode(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
    mode: String,
) -> Result<String, String> {
    let normalized = normalize_voice_typing_trigger_mode(&mode).to_string();
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    rebind_global_shortcuts(
        &app,
        &bindings,
        &ai.hover_shortcut,
        &ai.voice_typing_shortcut,
        ai.voice_typing_enabled,
        &normalized,
    )?;

    if let Ok(mut ai_mut) = controller.storage.get_ai_settings() {
        ai_mut.voice_typing_trigger_mode = normalized.clone();
        let _ = controller.storage.save_ai_settings(&ai_mut);
    }
    let tel = controller.update_telemetry(|t| t.voice_typing_trigger_mode = normalized.clone());
    controller
        .events
        .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
    Ok(normalized)
}

fn setup_menubar_tray(
    app: &tauri::App,
    tray_ctrl: AppController,
    shortcut_label: &str,
    vt_label: &str,
) -> tauri::Result<()> {
    let open_main = MenuItem::with_id(app, "open_main", "backtext öffnen", true, None::<&str>)?;
    let open_hover = MenuItem::with_id(
        app,
        "open_hover",
        format!("Hover-Assistent ({shortcut_label})"),
        true,
        None::<&str>,
    )?;
    let toggle_vt = MenuItem::with_id(
        app,
        "toggle_voice_typing",
        format!("Voice Typing starten/stoppen ({vt_label})"),
        true,
        None::<&str>,
    )?;
    let sep1 = PredefinedMenuItem::separator(app)?;
    let pause_15 = MenuItem::with_id(
        app,
        "pause_15",
        "Kontexterfassung 15 Min pausieren",
        true,
        None::<&str>,
    )?;
    let pause_60 = MenuItem::with_id(
        app,
        "pause_60",
        "Kontexterfassung 1 Std pausieren",
        true,
        None::<&str>,
    )?;
    let resume = MenuItem::with_id(
        app,
        "resume",
        "Kontexterfassung fortsetzen",
        true,
        None::<&str>,
    )?;
    let sep2 = PredefinedMenuItem::separator(app)?;
    let quit = MenuItem::with_id(app, "quit", "backtext beenden", true, None::<&str>)?;

    let tray_menu = Menu::with_items(
        app,
        &[
            &open_main,
            &open_hover,
            &toggle_vt,
            &sep1,
            &pause_15,
            &pause_60,
            &resume,
            &sep2,
            &quit,
        ],
    )?;

    let mut builder = TrayIconBuilder::new()
        .menu(&tray_menu)
        .tooltip("backtext — Ambient Context & Meeting Memory")
        .on_menu_event(move |app_handle, event| match event.id.as_ref() {
            "open_main" => {
                if let Some(w) = app_handle.get_webview_window("main") {
                    let _ = w.show();
                    let _ = w.set_focus();
                }
            }
            "open_hover" => {
                let _ = toggle_hover_overlay(app_handle.clone());
            }
            "toggle_voice_typing" => {
                let ctrl = tray_ctrl.clone();
                tauri::async_runtime::spawn(async move {
                    if let Err(err) = ctrl.toggle_voice_typing("system").await {
                        tracing::warn!("Menubar voice typing failed: {err}");
                    }
                });
            }
            "pause_15" => {
                tray_ctrl.set_capture_pause(Some(15), None);
            }
            "pause_60" => {
                tray_ctrl.set_capture_pause(Some(60), None);
            }
            "resume" => {
                tray_ctrl.set_capture_pause(None, None);
            }
            "quit" => {
                app_handle.exit(0);
            }
            _ => {}
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }
    let _ = builder.build(app)?;
    Ok(())
}

pub fn run() {
    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .try_init()
        .ok();

    let controller = AppController::open_default().expect("Failed to initialize backtext storage");
    let setup_controller = controller.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--silent-launch"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    let (is_vt, is_dict_enter, is_dict_escape, vt_is_hold) = app
                        .try_state::<ShortcutBindings>()
                        .map(|b| {
                            (
                                b.voice_typing
                                    .lock()
                                    .map(|sc| sc == *shortcut)
                                    .unwrap_or(false),
                                b.dictation_enter
                                    .lock()
                                    .map(|sc| sc == *shortcut)
                                    .unwrap_or(false),
                                b.dictation_escape
                                    .lock()
                                    .map(|sc| sc == *shortcut)
                                    .unwrap_or(false),
                                b.voice_typing_trigger_mode.lock().as_str() == "hold",
                            )
                        })
                        .unwrap_or((false, false, false, false));

                    // In Push-to-Talk ("hold") mode, releasing the Voice Typing shortcut finishes & pastes
                    if event.state() == ShortcutState::Released {
                        if is_vt && vt_is_hold {
                            if let Some(ctrl_state) = app.try_state::<AppController>() {
                                let ctrl = ctrl_state.inner().clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Err(err) = ctrl.finish_voice_typing_hold().await {
                                        tracing::warn!("Voice typing hold release failed: {err}");
                                    }
                                });
                            }
                        }
                        return;
                    }
                    if event.state() != ShortcutState::Pressed {
                        return;
                    }

                    if is_dict_enter {
                        set_dictation_action_shortcuts(app, false);
                        if let Some(ctrl_state) = app.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) = ctrl.stop_dictation().await {
                                    tracing::warn!("Voice typing Enter finish failed: {err}");
                                }
                            });
                        }
                    } else if is_dict_escape {
                        set_dictation_action_shortcuts(app, false);
                        if let Some(ctrl_state) = app.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) = ctrl.cancel_dictation().await {
                                    tracing::warn!("Voice typing Escape cancel failed: {err}");
                                }
                            });
                        }
                    } else if is_vt {
                        if let Some(ctrl_state) = app.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if vt_is_hold {
                                    if let Err(err) = ctrl.start_voice_typing_hold("system").await {
                                        tracing::warn!("Voice typing hold start failed: {err}");
                                    }
                                } else if let Err(err) = ctrl.toggle_voice_typing("system").await {
                                    tracing::warn!("Voice typing shortcut failed: {err}");
                                }
                            });
                        }
                    } else {
                        let _ = toggle_hover_overlay(app.clone());
                    }
                })
                .build(),
        )
        .manage(controller)
        .manage(ShortcutBindings::default())
        .setup(move |app| {
            // Protect Hover assistant and global Dictation HUD from screen capture / screen sharing
            if let Some(hover_win) = app.get_webview_window("hover") {
                let _ = hover_win.set_content_protected(true);
            }
            if let Some(dict_win) = app.get_webview_window("dictation") {
                let _ = dict_win.set_content_protected(true);
                let _ = dict_win.set_focusable(false);
                let _ = dict_win.set_always_on_top(true);
                #[cfg(target_os = "macos")]
                configure_macos_nonactivating_hud(&dict_win);
            }

            // Clicking a native macOS notification brings backtext (NOT Script Editor!) to the front
            // and opens the associated meeting briefing or settings update view directly.
            let handle_for_notif = app.handle().clone();
            let _ = app.notification().on_action(move |performed| {
                if let Some(win) = handle_for_notif.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
                if let Some(notif) = performed.notification() {
                    if let Some(meeting_id) =
                        notif.extra().get("meeting_id").and_then(|v| v.as_str())
                    {
                        let _ = handle_for_notif.emit(
                            "backtext://open-meeting",
                            serde_json::json!({ "meeting_id": meeting_id }),
                        );
                    } else if let Some(route) =
                        notif.extra().get("open_route").and_then(|v| v.as_str())
                    {
                        let _ = handle_for_notif.emit(
                            "backtext://open-route",
                            serde_json::json!({ "route": route }),
                        );
                    }
                }
            });

            // Read initial autostart state cleanly
            let autostart_active = app.autolaunch().is_enabled().unwrap_or(false);
            setup_controller.update_telemetry(|t| t.autostart_enabled = autostart_active);

            // Register user-configured global hotkeys (Hover Overlay + System-Wide Voice Typing)
            let saved_ai = setup_controller
                .storage
                .get_ai_settings()
                .unwrap_or_default();
            let hover_spec = saved_ai.hover_shortcut.clone();
            let vt_spec = saved_ai.voice_typing_shortcut.clone();
            let vt_enabled = saved_ai.voice_typing_enabled;
            let vt_mode = normalize_voice_typing_trigger_mode(&saved_ai.voice_typing_trigger_mode)
                .to_string();
            let bindings = app.state::<ShortcutBindings>();
            if let Err(err) = rebind_global_shortcuts(
                app.handle(),
                &bindings,
                &hover_spec,
                &vt_spec,
                vt_enabled,
                &vt_mode,
            ) {
                tracing::warn!("Initial global shortcut binding warning: {err}");
                // Ensure fallback hover shortcut is attempted
                let fallback_hover = Shortcut::new(Some(Modifiers::ALT), Code::Space);
                if app.global_shortcut().register(fallback_hover).is_ok() {
                    *bindings.hover.lock() = Some(fallback_hover);
                }
            }
            let display_shortcut = format_shortcut_display(&hover_spec);
            let display_vt = format_shortcut_display(&vt_spec);
            setup_controller.update_telemetry(|t| {
                t.global_shortcut = display_shortcut.clone();
                t.voice_typing_shortcut = display_vt.clone();
                t.voice_typing_trigger_mode = vt_mode.clone();
            });

            // Forward Rust EventBus events directly into Tauri webview windows for live token & audio streaming,
            // dispatch native macOS notifications as `ai.backtext.desktop`,
            // and control the global non-activating Dictation HUD window over all apps (Word, Safari, etc.).
            let mut rx = setup_controller.events.subscribe();
            let app_handle_for_events = app.handle().clone();
            let hud_gen = Arc::new(AtomicU64::new(0));
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            if let BacktextEvent::NativeNotificationRequested {
                                ref title,
                                ref body,
                                ref meeting_id,
                            } = ev
                            {
                                let mut builder = app_handle_for_events
                                    .notification()
                                    .builder()
                                    .title(title)
                                    .body(body);
                                if let Some(ref mid) = meeting_id {
                                    builder = builder.extra("meeting_id", mid.clone());
                                } else if title.starts_with("Update verfügbar") {
                                    builder = builder.extra("open_route", "settings:system");
                                }
                                if let Err(err) = builder.show() {
                                    tracing::warn!("Native notification failed: {err}");
                                }
                            }

                            if let BacktextEvent::VoiceTypingStateChanged {
                                active,
                                ref mode,
                                ref status,
                                ..
                            } = ev
                            {
                                if mode == "system" {
                                    set_dictation_action_shortcuts(&app_handle_for_events, active);
                                    let next_gen = hud_gen.fetch_add(1, Ordering::SeqCst) + 1;
                                    if let Some(hud) =
                                        app_handle_for_events.get_webview_window("dictation")
                                    {
                                        let is_detailed = app_handle_for_events
                                            .try_state::<AppController>()
                                            .and_then(|c| c.storage.get_ai_settings().ok())
                                            .map(|s| s.voice_typing_hud_detail == "detailed")
                                            .unwrap_or(false);
                                        let (logical_w, logical_h) = if is_detailed {
                                            (504.0_f64, 172.0_f64)
                                        } else {
                                            (236.0_f64, 56.0_f64)
                                        };
                                        let _ = hud.set_size(tauri::Size::Logical(
                                            tauri::LogicalSize::new(logical_w, logical_h),
                                        ));
                                        let _ = hud.set_content_protected(true);
                                        let _ = hud.set_focusable(false);
                                        #[cfg(not(target_os = "macos"))]
                                        let _ = hud.set_always_on_top(true);
                                        if let Ok(Some(mon)) = hud.primary_monitor() {
                                            let m_pos = mon.position();
                                            let m_size = mon.size();
                                            let scale = mon.scale_factor();
                                            let w_size = tauri::PhysicalSize::new(
                                                (logical_w * scale) as u32,
                                                (logical_h * scale) as u32,
                                            );
                                            let x = m_pos.x
                                                + ((m_size.width as i32 - w_size.width as i32) / 2);
                                            let y = m_pos.y + m_size.height as i32
                                                - w_size.height as i32
                                                - (84.0 * scale) as i32;
                                            let _ = hud.set_position(tauri::Position::Physical(
                                                tauri::PhysicalPosition::new(x, y),
                                            ));
                                        }
                                        #[cfg(target_os = "macos")]
                                        show_macos_hud_without_activating(&hud);
                                        #[cfg(not(target_os = "macos"))]
                                        let _ = hud.show();
                                    }
                                    // Keep HUD visible while listening or transcribing; hide quickly on cancel or 1s after completion
                                    if !active && !status.contains("Transkribiert & bereinigt") {
                                        let delay_ms =
                                            if status == "Abgebrochen" { 180 } else { 1000 };
                                        let handle_hide = app_handle_for_events.clone();
                                        let gen_ref = hud_gen.clone();
                                        tauri::async_runtime::spawn(async move {
                                            tokio::time::sleep(std::time::Duration::from_millis(
                                                delay_ms,
                                            ))
                                            .await;
                                            if gen_ref.load(Ordering::SeqCst) == next_gen {
                                                if let Some(hud) =
                                                    handle_hide.get_webview_window("dictation")
                                                {
                                                    let _ = hud.hide();
                                                }
                                            }
                                        });
                                    }
                                }
                            }

                            if let BacktextEvent::UpdateInstallProgress { ref stage, .. } = ev {
                                if stage == "restarting" {
                                    let handle_exit = app_handle_for_events.clone();
                                    tauri::async_runtime::spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_millis(500))
                                            .await;
                                        handle_exit.exit(0);
                                    });
                                }
                            }

                            let _ = app_handle_for_events.emit("backtext://event", &ev);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // Start autonomous background capture, meeting detector & calendar sync loop
            let daemon_ctrl = setup_controller.clone();
            tauri::async_runtime::spawn(async move {
                daemon_loop::spawn_background_daemon(daemon_ctrl);
            });

            // Spawn embedded Streamable HTTP MCP & SSE server on localhost:39421
            let mcp_port = setup_controller
                .storage
                .get_mcp_policy()
                .map(|p| p.http_port)
                .unwrap_or(39421);
            let server_ctrl = setup_controller.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) =
                    http_server::spawn_local_http_and_mcp_server(server_ctrl, mcp_port).await
                {
                    tracing::warn!("Local HTTP/MCP server already bound or unavailable: {err}");
                }
            });

            if let Err(err) = setup_menubar_tray(
                app,
                setup_controller.clone(),
                &display_shortcut,
                &display_vt,
            ) {
                tracing::warn!("Menubar tray initialization skipped: {err}");
            }

            Ok(())
        })
        .on_window_event(|window, event| {
            // Keep running quietly in background menubar when closing main window
            if window.label() == "main" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            backtext_rpc,
            toggle_hover_overlay,
            hide_hover_overlay,
            set_autostart_enabled,
            set_global_shortcut,
            set_voice_typing_shortcut,
            set_voice_typing_trigger_mode,
            start_shortcut_recording,
            stop_shortcut_recording
        ])
        .build(tauri::generate_context!())
        .expect("error while building backtext Tauri application")
        .run(|app_handle, event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen { .. } = event {
                if let Some(win) = app_handle.get_webview_window("main") {
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                }
            }
            let _ = (&app_handle, &event);
        });
}
