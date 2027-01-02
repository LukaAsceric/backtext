pub mod controller;
pub mod daemon_loop;
mod file_commands;
pub mod http_server;
pub mod hud_geometry;
mod live_overlays;
pub mod privacy_shield;
pub mod shortcut_engine;
pub mod updater;

#[cfg(test)]
mod scheduled_meeting_matching_tests;

use backtext_core::BacktextEvent;
use controller::{format_shortcut_display, normalize_voice_typing_trigger_mode, AppController};
use serde_json::Value;
use shortcut_engine::{
    plan_shortcut_bindings, resolve_carbon_shortcut_action, CarbonShortcutAction, ShortcutSlot,
};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::TrayIconBuilder,
    Emitter, Manager, State,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt as AutostartManagerExt};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut};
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

    if cmd == "undo_auto_added_vocabulary" && !controller.is_dictation_active_or_starting() {
        hide_dictation_hud(&app);
    }

    if cmd == "get_bootstrap" {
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
                    &ai.voice_typing_context_shortcut,
                    ai.voice_typing_enabled,
                    &ai.voice_typing_trigger_mode,
                    None,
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

#[tauri::command]
fn set_dock_icon_hidden(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    hidden: bool,
) -> Result<bool, String> {
    controller
        .storage
        .set_hide_dock_icon(hidden)
        .map_err(|e| e.to_string())?;
    let tel = controller.update_telemetry(|t| t.hide_dock_icon = hidden);
    controller
        .events
        .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
    #[cfg(target_os = "macos")]
    {
        let policy = if hidden {
            tauri::ActivationPolicy::Accessory
        } else {
            tauri::ActivationPolicy::Regular
        };
        app.set_activation_policy(policy)
            .map_err(|e| e.to_string())?;
        if let Some(w) = app.get_webview_window("main") {
            if w.is_visible().unwrap_or(false) {
                let _ = app.show();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = &app;
    Ok(hidden)
}

#[tauri::command]
fn set_window_zoom(window: tauri::WebviewWindow, scale: f64) -> Result<f64, String> {
    if window.label() == "dictation" {
        return Ok(1.0);
    }
    let clamped = if scale.is_finite() {
        (scale * 100.0).round() / 100.0
    } else {
        1.0
    }
    .clamp(0.75, 1.5);
    window.set_zoom(clamped).map_err(|e| e.to_string())?;
    Ok(clamped)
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
                let _: () = objc2::msg_send![ns_win, setAcceptsMouseMovedEvents: true];
            }
        }
    });
}

/// Resolves the monitor under the mouse cursor in global logical points for HUD placement.
/// Returns `(monitor area, cursor position, primary scale factor)`.
/// Monitor and mouse position for the HUD. `focus` selects the monitor instead of the mouse.
fn resolve_hud_target_area(
    hud: &tauri::WebviewWindow,
    focus: Option<(f64, f64)>,
) -> (
    Option<hud_geometry::MonitorLogicalArea>,
    Option<(f64, f64)>,
    f64,
) {
    let primary_mon = hud.primary_monitor().ok().flatten();
    let primary_scale = primary_mon
        .as_ref()
        .map(|m| m.scale_factor().max(1.0))
        .unwrap_or(1.0);
    let cursor_log = hud
        .cursor_position()
        .ok()
        .map(|cp| hud_geometry::cursor_physical_to_logical(cp.x, cp.y, primary_scale));
    let monitor_to_area = |m: &tauri::Monitor| {
        let s = m.scale_factor().max(1.0);
        let pos = m.position().to_logical::<f64>(s);
        let size = m.size().to_logical::<f64>(s);
        let wa = m.work_area();
        let wa_pos = wa.position.to_logical::<f64>(s);
        let wa_size = wa.size.to_logical::<f64>(s);
        hud_geometry::MonitorLogicalArea {
            bounds: hud_geometry::LogicalRect {
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
            },
            work_area: hud_geometry::LogicalRect {
                x: wa_pos.x,
                y: wa_pos.y,
                width: wa_size.width,
                height: wa_size.height,
            },
        }
    };
    let mut monitor_areas: Vec<hud_geometry::MonitorLogicalArea> = hud
        .available_monitors()
        .ok()
        .map(|mons| mons.iter().map(monitor_to_area).collect())
        .unwrap_or_default();
    if monitor_areas.is_empty() {
        if let Some(ref pm) = primary_mon {
            monitor_areas.push(monitor_to_area(pm));
        }
    }
    (
        hud_geometry::select_monitor_for_cursor(&monitor_areas, focus.or(cursor_log)),
        cursor_log,
        primary_scale,
    )
}

fn hide_dictation_hud(app: &tauri::AppHandle) {
    if let Some(hud) = app.get_webview_window("dictation") {
        let _ = hud.emit("backtext://hud-hidden", ());
        let _ = hud.hide();
    }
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
                let _: () = objc2::msg_send![ns_win, setAcceptsMouseMovedEvents: true];
                let _: () = objc2::msg_send![ns_win, orderFrontRegardless];
            }
        }
    });
}

/// Global top-left logical center `(x, y)` of the currently open Radial HUD plus the primary
/// monitor's scale factor used by `tao` to encode `cursor_position()`.
#[derive(Clone, Copy)]
struct RadialHudOrigin {
    center_log_x: f64,
    center_log_y: f64,
    primary_scale: f64,
}

#[derive(Default)]
struct ShortcutBindings {
    hover: parking_lot::Mutex<Option<Shortcut>>,
    voice_typing: parking_lot::Mutex<Option<Shortcut>>,
    voice_typing_context: parking_lot::Mutex<Option<Shortcut>>,
    voice_typing_trigger_mode: parking_lot::Mutex<String>,
    dictation_enter: parking_lot::Mutex<Option<Shortcut>>,
    dictation_escape: parking_lot::Mutex<Option<Shortcut>>,
    live_assist: parking_lot::Mutex<Option<Shortcut>>,
    cheat_sheet: parking_lot::Mutex<Option<Shortcut>>,
    live_assist_escape: parking_lot::Mutex<Option<Shortcut>>,
    radial_origin: parking_lot::Mutex<Option<RadialHudOrigin>>,
    radial_pointer_task: parking_lot::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    modifier_watcher_task: parking_lot::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    modifier_watcher_active_tx: parking_lot::Mutex<Option<tokio::sync::watch::Sender<bool>>>,
    modifier_watcher_cmd_tx:
        parking_lot::Mutex<Option<tokio::sync::mpsc::UnboundedSender<&'static str>>>,
    watcher_generation: AtomicU64,
    recorder_task: parking_lot::Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    last_ax_granted: parking_lot::Mutex<Option<bool>>,
}

/// Applies the live OS cursor position relative to the open Radial HUD origin before finishing a
/// Push-to-Talk dictation so Hover/Flick-to-Select works reliably across Spaces, monitors & DPIs.
fn resolve_radial_selection_at_cursor(app: &tauri::AppHandle, ctrl: &AppController) {
    let origin = app
        .try_state::<ShortcutBindings>()
        .and_then(|b| *b.radial_origin.lock());
    let Some(origin) = origin else {
        return;
    };
    let Some(hud) = app.get_webview_window("dictation") else {
        return;
    };
    if let Ok(cursor) = hud.cursor_position() {
        let (cx_log, cy_log) =
            hud_geometry::cursor_physical_to_logical(cursor.x, cursor.y, origin.primary_scale);
        let dx = cx_log - origin.center_log_x;
        let dy = cy_log - origin.center_log_y;
        ctrl.apply_radial_cursor_selection_if_active(dx, dy, 52.0);
    }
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

/// Starts or stops the lightweight native `backtext-macos-sensor watch-hotkey` supervisor whenever
/// Hover, Voice Typing, or Screen-Context Voice Typing uses a modifier-only / double-tap trigger
/// (`DoubleTap:Option`, `Modifier:Option`, `Modifier:Fn`, etc.) or when dictation Escape cancellation is enabled.
/// Automatically restarts on unexpected exit or Accessibility permission upgrade with bounded backoff.
fn sync_modifier_hotkey_watcher(
    app: &tauri::AppHandle,
    bindings: &ShortcutBindings,
    hover_mod_spec: Option<&str>,
    vt_mod_spec: Option<&str>,
    vt_ctx_mod_spec: Option<&str>,
    vt_trigger_mode: &str,
    vt_enabled: bool,
) {
    let watcher_gen = bindings.watcher_generation.fetch_add(1, Ordering::SeqCst) + 1;
    *bindings.modifier_watcher_active_tx.lock() = None;
    *bindings.modifier_watcher_cmd_tx.lock() = None;
    if let Some(old) = bindings.modifier_watcher_task.lock().take() {
        old.abort();
    }
    if hover_mod_spec.is_none() && vt_mod_spec.is_none() && vt_ctx_mod_spec.is_none() && !vt_enabled
    {
        return;
    }
    let Some(sensor_bin) = detect_macos_sensor_binary_for_hotkeys() else {
        tracing::warn!("Hotkey watcher requested, but backtext-macos-sensor binary not found");
        return;
    };

    let hover_arg = hover_mod_spec.unwrap_or("none").to_string();
    let voice_arg = vt_mod_spec.unwrap_or("none").to_string();
    let voice_ctx_arg = vt_ctx_mod_spec.unwrap_or("none").to_string();
    let mode_arg = normalize_voice_typing_trigger_mode(vt_trigger_mode).to_string();
    let app_handle = app.clone();

    let initial_active = app
        .try_state::<AppController>()
        .map(|c| c.is_dictation_active())
        .unwrap_or(false);
    let (active_tx, active_rx) = tokio::sync::watch::channel(initial_active);
    let (cmd_tx, cmd_rx) = tokio::sync::mpsc::unbounded_channel::<&'static str>();
    *bindings.modifier_watcher_active_tx.lock() = Some(active_tx);
    *bindings.modifier_watcher_cmd_tx.lock() = Some(cmd_tx);
    let shared_cmd_rx = Arc::new(tokio::sync::Mutex::new(cmd_rx));

    let handle = tauri::async_runtime::spawn(async move {
        let mut backoff_ms: u64 = 500;
        loop {
            let is_current = app_handle
                .try_state::<ShortcutBindings>()
                .map(|b| b.watcher_generation.load(Ordering::SeqCst) == watcher_gen)
                .unwrap_or(false);
            if !is_current {
                break;
            }
            let mut cmd = tokio::process::Command::new(&sensor_bin);
            cmd.args([
                "watch-hotkey",
                "--hover",
                &hover_arg,
                "--voice",
                &voice_arg,
                "--voice-context",
                &voice_ctx_arg,
                "--voice-mode",
                &mode_arg,
            ]);
            if vt_enabled {
                cmd.arg("--watch-escape");
            }
            let mut child = match cmd
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
            {
                Ok(c) => c,
                Err(err) => {
                    tracing::warn!("Failed to spawn backtext-macos-sensor watch-hotkey: {err}");
                    tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                    backoff_ms = (backoff_ms * 2).min(5_000);
                    continue;
                }
            };

            let mut child_active_rx = active_rx.clone();
            let child_cmd_rx = shared_cmd_rx.clone();
            let initial_state = *child_active_rx.borrow_and_update();

            let stdin_writer = child.stdin.take().map(|mut stdin| {
                tauri::async_runtime::spawn(async move {
                    use tokio::io::AsyncWriteExt;
                    let init_msg: &[u8] = if initial_state {
                        b"dictation_active=1\n"
                    } else {
                        b"dictation_active=0\n"
                    };
                    if stdin.write_all(init_msg).await.is_err() || stdin.flush().await.is_err() {
                        return;
                    }
                    loop {
                        tokio::select! {
                            res = child_active_rx.changed() => {
                                if res.is_err() {
                                    break;
                                }
                                let active = *child_active_rx.borrow();
                                let msg: &[u8] = if active {
                                    b"dictation_active=1\n"
                                } else {
                                    b"dictation_active=0\n"
                                };
                                if stdin.write_all(msg).await.is_err() || stdin.flush().await.is_err() {
                                    break;
                                }
                            }
                            maybe_cmd = async {
                                let mut guard = child_cmd_rx.lock().await;
                                guard.recv().await
                            } => {
                                match maybe_cmd {
                                    Some(line) => {
                                        if stdin.write_all(line.as_bytes()).await.is_err()
                                            || stdin.flush().await.is_err()
                                        {
                                            break;
                                        }
                                    }
                                    None => break,
                                }
                            }
                        }
                    }
                    drop(stdin);
                })
            });

            let Some(stdout) = child.stdout.take() else {
                if let Some(writer) = stdin_writer {
                    writer.abort();
                }
                let _ = child.kill().await;
                tokio::time::sleep(std::time::Duration::from_millis(backoff_ms)).await;
                backoff_ms = (backoff_ms * 2).min(5_000);
                continue;
            };
            let mut lines = BufReader::new(stdout).lines();
            let mut fast_upgrade = false;
            let mut stop_supervisor = false;

            while let Ok(Some(line)) = lines.next_line().await {
                let still_current = app_handle
                    .try_state::<ShortcutBindings>()
                    .map(|b| b.watcher_generation.load(Ordering::SeqCst) == watcher_gen)
                    .unwrap_or(false);
                if !still_current {
                    stop_supervisor = true;
                    break;
                }
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                let ev = v.get("event").and_then(|s| s.as_str()).unwrap_or("");
                match ev {
                    "ready" => {
                        backoff_ms = 500;
                    }
                    "idle" => {
                        stop_supervisor = true;
                        break;
                    }
                    "upgrade_needed" => {
                        fast_upgrade = true;
                        backoff_ms = 500;
                        break;
                    }
                    "hover_toggle" => {
                        let _ = toggle_hover_overlay(app_handle.clone());
                    }
                    "dictation_escape" => {
                        set_dictation_action_shortcuts(&app_handle, DictationKeys::Off);
                        if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) = ctrl.cancel_dictation().await {
                                    tracing::warn!("Sensor Escape dictation cancel failed: {err}");
                                }
                            });
                        }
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
                    "voice_context_toggle" => {
                        if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) =
                                    ctrl.toggle_voice_typing_with_context("system", true).await
                                {
                                    tracing::warn!("Modifier context voice toggle failed: {err}");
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
                    "voice_context_down" => {
                        if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            tauri::async_runtime::spawn(async move {
                                if let Err(err) = ctrl
                                    .start_voice_typing_hold_with_context("system", true)
                                    .await
                                {
                                    tracing::warn!(
                                        "Modifier context voice hold start failed: {err}"
                                    );
                                }
                            });
                        }
                    }
                    "voice_up" | "voice_context_up" => {
                        if let Some(ctrl_state) = app_handle.try_state::<AppController>() {
                            let ctrl = ctrl_state.inner().clone();
                            let app_for_cursor = app_handle.clone();
                            tauri::async_runtime::spawn(async move {
                                resolve_radial_selection_at_cursor(&app_for_cursor, &ctrl);
                                if let Err(err) = ctrl.finish_voice_typing_hold().await {
                                    tracing::warn!("Modifier voice hold finish failed: {err}");
                                }
                            });
                        }
                    }
                    _ => {}
                }
            }

            if let Some(writer) = stdin_writer {
                writer.abort();
            }
            let _ = child.kill().await;
            if stop_supervisor {
                break;
            }
            let wait_ms = if fast_upgrade {
                300
            } else {
                let d = backoff_ms;
                backoff_ms = (backoff_ms * 2).min(5_000);
                d
            };
            tokio::time::sleep(std::time::Duration::from_millis(wait_ms)).await;
        }
    });

    *bindings.modifier_watcher_task.lock() = Some(handle);
}

fn send_modifier_watcher_cancel(app: &tauri::AppHandle) {
    if let Some(bindings) = app.try_state::<ShortcutBindings>() {
        if let Some(tx) = bindings.modifier_watcher_cmd_tx.lock().as_ref() {
            let _ = tx.send("dictation_cancel\n");
        }
    }
}

/// Global keys that a system-wide dictation takes over for a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DictationKeys {
    Off,
    /// The recording is over, but the edit of selected text can still be cancelled.
    Escape,
    EnterAndEscape,
}

impl DictationKeys {
    fn for_state(active: bool, status: &str) -> Self {
        if active {
            Self::EnterAndEscape
        } else if status == controller::VOICE_EDIT_WORKING_STATUS {
            Self::Escape
        } else {
            Self::Off
        }
    }
}

/// Temporarily binds global `Enter` (finish & paste in Toggle mode) and `Escape` (cancel) ONLY while
/// system-wide Voice Typing is actively listening (because the floating HUD is non-activating
/// so keyboard focus stays in Word/Safari/etc.), and `Escape` alone while selected text is edited.
/// Immediately unregisters both afterwards.
fn set_dictation_action_shortcuts(app: &tauri::AppHandle, keys: DictationKeys) {
    let enable = keys != DictationKeys::Off;
    let Some(bindings) = app.try_state::<ShortcutBindings>() else {
        return;
    };
    if let Some(tx) = bindings.modifier_watcher_active_tx.lock().as_ref() {
        tx.send_if_modified(|cur| {
            if *cur != enable {
                *cur = enable;
                true
            } else {
                false
            }
        });
    }
    let is_hold_mode = bindings.voice_typing_trigger_mode.lock().as_str() == "hold";
    let gs = app.global_shortcut();
    if keys != DictationKeys::EnterAndEscape {
        if let Some(sc) = bindings.dictation_enter.lock().take() {
            let _ = gs.unregister(sc);
        }
    }
    if enable {
        // Escape cancels the dictation first. The answer card gets it back afterwards.
        live_overlays::set_escape(app, &bindings, false);
        if keys == DictationKeys::EnterAndEscape && !is_hold_mode {
            let enter_sc = Shortcut::new(None, Code::Enter);
            let mut enter_guard = bindings.dictation_enter.lock();
            if enter_guard.is_none() && gs.register(enter_sc).is_ok() {
                *enter_guard = Some(enter_sc);
            }
        }
        let esc_sc = Shortcut::new(None, Code::Escape);
        let mut esc_guard = bindings.dictation_escape.lock();
        if esc_guard.is_none() && gs.register(esc_sc).is_ok() {
            *esc_guard = Some(esc_sc);
        }
    } else {
        if let Some(sc) = bindings.dictation_escape.lock().take() {
            let _ = gs.unregister(sc);
        }
        live_overlays::sync_escape(app, &bindings);
    }
}

#[allow(clippy::too_many_arguments)]
fn rebind_global_shortcuts(
    app: &tauri::AppHandle,
    bindings: &ShortcutBindings,
    hover_spec: &str,
    vt_spec: &str,
    vt_ctx_spec: &str,
    vt_enabled: bool,
    vt_trigger_mode: &str,
    changed_slot: Option<ShortcutSlot>,
) -> Result<(), String> {
    let mode_norm = normalize_voice_typing_trigger_mode(vt_trigger_mode);
    let plan = plan_shortcut_bindings(hover_spec, vt_spec, vt_ctx_spec, vt_enabled)?;
    if changed_slot.is_some() {
        live_overlays::ensure_not_used(app, &[hover_spec, vt_spec, vt_ctx_spec])?;
    }

    let gs = app.global_shortcut();
    *bindings.dictation_enter.lock() = None;
    *bindings.dictation_escape.lock() = None;
    live_overlays::forget_bindings(bindings);
    let _ = gs.unregister_all();

    let mut hover_err: Option<String> = None;
    let mut vt_err: Option<String> = None;
    let mut vt_ctx_err: Option<String> = None;

    if let Some(hsc) = plan.hover_carbon() {
        match gs.register(hsc) {
            Ok(()) => {
                *bindings.hover.lock() = Some(hsc);
            }
            Err(e) => {
                *bindings.hover.lock() = None;
                tracing::warn!("Could not register hover shortcut '{hover_spec}': {e}");
                hover_err = Some(format!(
                    "Shortcut '{hover_spec}' konnte nicht registriert werden (evtl. bereits durch macOS oder eine andere App belegt): {e}"
                ));
            }
        }
    } else {
        *bindings.hover.lock() = None;
    }

    if let Some(vt) = plan.vt_carbon() {
        match gs.register(vt) {
            Ok(()) => {
                *bindings.voice_typing.lock() = Some(vt);
            }
            Err(err) => {
                tracing::warn!("Could not register voice typing shortcut '{vt_spec}': {err}");
                *bindings.voice_typing.lock() = None;
                vt_err = Some(format!(
                    "Voice-Typing-Shortcut '{vt_spec}' konnte nicht registriert werden: {err}"
                ));
            }
        }
    } else {
        *bindings.voice_typing.lock() = None;
    }

    if let Some(vtc) = plan.vt_ctx_carbon() {
        match gs.register(vtc) {
            Ok(()) => {
                *bindings.voice_typing_context.lock() = Some(vtc);
            }
            Err(err) => {
                tracing::warn!(
                    "Could not register screen-context voice typing shortcut '{vt_ctx_spec}': {err}"
                );
                *bindings.voice_typing_context.lock() = None;
                vt_ctx_err = Some(format!(
                    "Kontext-Diktat-Shortcut '{vt_ctx_spec}' konnte nicht registriert werden: {err}"
                ));
            }
        }
    } else {
        *bindings.voice_typing_context.lock() = None;
    }

    live_overlays::bind_shortcuts(app, bindings);

    *bindings.voice_typing_trigger_mode.lock() = mode_norm.to_string();
    sync_modifier_hotkey_watcher(
        app,
        bindings,
        plan.hover_native(),
        plan.vt_native(),
        plan.vt_ctx_native(),
        mode_norm,
        vt_enabled,
    );

    let relevant_err = match changed_slot {
        Some(ShortcutSlot::Hover) => hover_err,
        Some(ShortcutSlot::VoiceTyping) => vt_err,
        Some(ShortcutSlot::VoiceTypingContext) => vt_ctx_err,
        None => hover_err.or(vt_err).or(vt_ctx_err),
    };
    if let Some(err) = relevant_err {
        return Err(err);
    }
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
    if let Err(err) = rebind_global_shortcuts(
        &app,
        &bindings,
        trimmed,
        &ai.voice_typing_shortcut,
        &ai.voice_typing_context_shortcut,
        ai.voice_typing_enabled,
        &ai.voice_typing_trigger_mode,
        Some(ShortcutSlot::Hover),
    ) {
        let _ = rebind_global_shortcuts(
            &app,
            &bindings,
            &ai.hover_shortcut,
            &ai.voice_typing_shortcut,
            &ai.voice_typing_context_shortcut,
            ai.voice_typing_enabled,
            &ai.voice_typing_trigger_mode,
            None,
        );
        return Err(err);
    }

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
    if let Err(err) = rebind_global_shortcuts(
        &app,
        &bindings,
        &ai.hover_shortcut,
        trimmed,
        &ai.voice_typing_context_shortcut,
        true,
        &ai.voice_typing_trigger_mode,
        Some(ShortcutSlot::VoiceTyping),
    ) {
        let _ = rebind_global_shortcuts(
            &app,
            &bindings,
            &ai.hover_shortcut,
            &ai.voice_typing_shortcut,
            &ai.voice_typing_context_shortcut,
            ai.voice_typing_enabled,
            &ai.voice_typing_trigger_mode,
            None,
        );
        return Err(err);
    }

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

#[tauri::command]
fn set_voice_typing_context_shortcut(
    app: tauri::AppHandle,
    controller: State<'_, AppController>,
    bindings: State<'_, ShortcutBindings>,
    shortcut: String,
) -> Result<String, String> {
    let trimmed = shortcut.trim();
    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    let ai = controller.storage.get_ai_settings().unwrap_or_default();
    if let Err(err) = rebind_global_shortcuts(
        &app,
        &bindings,
        &ai.hover_shortcut,
        &ai.voice_typing_shortcut,
        trimmed,
        true,
        &ai.voice_typing_trigger_mode,
        Some(ShortcutSlot::VoiceTypingContext),
    ) {
        let _ = rebind_global_shortcuts(
            &app,
            &bindings,
            &ai.hover_shortcut,
            &ai.voice_typing_shortcut,
            &ai.voice_typing_context_shortcut,
            ai.voice_typing_enabled,
            &ai.voice_typing_trigger_mode,
            None,
        );
        return Err(err);
    }

    if let Ok(mut ai_mut) = controller.storage.get_ai_settings() {
        ai_mut.voice_typing_context_shortcut = trimmed.to_string();
        ai_mut.voice_typing_enabled = true;
        let _ = controller.storage.save_ai_settings(&ai_mut);
    }
    let display = format_shortcut_display(trimmed);
    let tel = controller.update_telemetry(|t| t.voice_typing_context_shortcut = display.clone());
    controller
        .events
        .publish(BacktextEvent::DaemonTelemetryUpdated(tel));
    Ok(display)
}

#[cfg(target_os = "macos")]
mod macos_modifier_poll {
    use crate::shortcut_engine::{build_modifier_snapshot, ModifierSnapshot};

    const K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE: i32 = 0;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceFlagsState(state_id: i32) -> u64;
        fn CGEventSourceKeyState(state_id: i32, key: u16) -> bool;
    }

    pub fn poll_flags() -> ModifierSnapshot {
        // SAFETY: Both CoreGraphics functions are pure read-only queries against the combined
        // Quartz session HID state with no pointer parameters or mutable shared state.
        unsafe {
            let flags = CGEventSourceFlagsState(K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE);
            build_modifier_snapshot(flags, |vk| {
                CGEventSourceKeyState(K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE, vk)
            })
        }
    }
}

#[tauri::command]
fn start_shortcut_recording(
    app: tauri::AppHandle,
    bindings: State<'_, ShortcutBindings>,
) -> Result<(), String> {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;

    bindings.watcher_generation.fetch_add(1, Ordering::SeqCst);
    if let Some(handle) = bindings.recorder_task.lock().take() {
        handle.abort();
    }
    *bindings.modifier_watcher_active_tx.lock() = None;
    *bindings.modifier_watcher_cmd_tx.lock() = None;
    if let Some(handle) = bindings.modifier_watcher_task.lock().take() {
        handle.abort();
    }
    if let Some(prev) = bindings.hover.lock().take() {
        let _ = app.global_shortcut().unregister(prev);
    }
    if let Some(prev) = bindings.voice_typing.lock().take() {
        let _ = app.global_shortcut().unregister(prev);
    }
    if let Some(prev) = bindings.voice_typing_context.lock().take() {
        let _ = app.global_shortcut().unregister(prev);
    }
    for slot in [&bindings.live_assist, &bindings.cheat_sheet] {
        if let Some(prev) = slot.lock().take() {
            let _ = app.global_shortcut().unregister(prev);
        }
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
        &ai.voice_typing_context_shortcut,
        ai.voice_typing_enabled,
        &ai.voice_typing_trigger_mode,
        None,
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
        &ai.voice_typing_context_shortcut,
        ai.voice_typing_enabled,
        &normalized,
        None,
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
                    #[cfg(target_os = "macos")]
                    let _ = app_handle.show();
                    let _ = w.unminimize();
                    let _ = w.show();
                    let _ = w.set_focus();
                    let _ = w.emit("backtext://window-shown", ());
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
    // Left over when the app was quit during an import.
    controller.clean_up_interrupted_import();

    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec!["--silent-launch"]),
        ))
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if live_overlays::handle_shortcut(app, shortcut, event.state()) {
                        return;
                    }
                    let (is_hover, is_vt, is_vt_ctx, is_dict_enter, is_dict_escape, vt_is_hold) =
                        app.try_state::<ShortcutBindings>()
                            .map(|b| {
                                (
                                    b.hover.lock().map(|sc| sc == *shortcut).unwrap_or(false),
                                    b.voice_typing
                                        .lock()
                                        .map(|sc| sc == *shortcut)
                                        .unwrap_or(false),
                                    b.voice_typing_context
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
                            .unwrap_or((false, false, false, false, false, false));

                    let action = resolve_carbon_shortcut_action(
                        is_hover,
                        is_vt,
                        is_vt_ctx,
                        is_dict_enter,
                        is_dict_escape,
                        vt_is_hold,
                        event.state(),
                    );
                    match action {
                        CarbonShortcutAction::FinishVoiceHold => {
                            if let Some(ctrl_state) = app.try_state::<AppController>() {
                                let ctrl = ctrl_state.inner().clone();
                                let app_for_cursor = app.clone();
                                tauri::async_runtime::spawn(async move {
                                    resolve_radial_selection_at_cursor(&app_for_cursor, &ctrl);
                                    if let Err(err) = ctrl.finish_voice_typing_hold().await {
                                        tracing::warn!("Voice typing hold release failed: {err}");
                                    }
                                });
                            }
                        }
                        CarbonShortcutAction::FinishDictationEnter => {
                            set_dictation_action_shortcuts(app, DictationKeys::Off);
                            if let Some(ctrl_state) = app.try_state::<AppController>() {
                                let ctrl = ctrl_state.inner().clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Err(err) = ctrl.stop_dictation().await {
                                        tracing::warn!("Voice typing Enter finish failed: {err}");
                                    }
                                });
                            }
                        }
                        CarbonShortcutAction::CancelDictationEscape => {
                            set_dictation_action_shortcuts(app, DictationKeys::Off);
                            if let Some(ctrl_state) = app.try_state::<AppController>() {
                                let ctrl = ctrl_state.inner().clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Err(err) = ctrl.cancel_dictation().await {
                                        tracing::warn!("Voice typing Escape cancel failed: {err}");
                                    }
                                });
                            }
                        }
                        CarbonShortcutAction::StartVoiceHold {
                            with_screen_context,
                        } => {
                            if let Some(ctrl_state) = app.try_state::<AppController>() {
                                let ctrl = ctrl_state.inner().clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Err(err) = ctrl
                                        .start_voice_typing_hold_with_context(
                                            "system",
                                            with_screen_context,
                                        )
                                        .await
                                    {
                                        tracing::warn!("Voice typing hold start failed: {err}");
                                    }
                                });
                            }
                        }
                        CarbonShortcutAction::ToggleVoice {
                            with_screen_context,
                        } => {
                            if let Some(ctrl_state) = app.try_state::<AppController>() {
                                let ctrl = ctrl_state.inner().clone();
                                tauri::async_runtime::spawn(async move {
                                    if let Err(err) = ctrl
                                        .toggle_voice_typing_with_context(
                                            "system",
                                            with_screen_context,
                                        )
                                        .await
                                    {
                                        tracing::warn!("Voice typing shortcut failed: {err}");
                                    }
                                });
                            }
                        }
                        CarbonShortcutAction::ToggleHover => {
                            let _ = toggle_hover_overlay(app.clone());
                        }
                        CarbonShortcutAction::Ignore => {}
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
                    #[cfg(target_os = "macos")]
                    let _ = handle_for_notif.show();
                    let _ = win.unminimize();
                    let _ = win.show();
                    let _ = win.set_focus();
                    let _ = win.emit("backtext://window-shown", ());
                }
                if let Some(notif) = performed.notification() {
                    if let Some(meeting_id) =
                        notif.extra().get("meeting_id").and_then(|v| v.as_str())
                    {
                        let _ = handle_for_notif.emit_to(
                            "main",
                            "backtext://open-meeting",
                            serde_json::json!({ "meeting_id": meeting_id }),
                        );
                    } else if let Some(route) =
                        notif.extra().get("open_route").and_then(|v| v.as_str())
                    {
                        let _ = handle_for_notif.emit_to(
                            "main",
                            "backtext://open-route",
                            serde_json::json!({ "route": route }),
                        );
                    }
                }
            });

            // Read initial autostart & Dock-icon visibility states cleanly
            let autostart_active = app.autolaunch().is_enabled().unwrap_or(false);
            let hide_dock_icon = setup_controller
                .storage
                .get_hide_dock_icon()
                .unwrap_or(false);
            setup_controller.update_telemetry(|t| {
                t.autostart_enabled = autostart_active;
                t.hide_dock_icon = hide_dock_icon;
            });
            #[cfg(target_os = "macos")]
            if hide_dock_icon {
                app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            }

            // Register user-configured global hotkeys (Hover Overlay + Standard & Screen-Context Voice Typing)
            let saved_ai = setup_controller
                .storage
                .get_ai_settings()
                .unwrap_or_default();
            let hover_spec = saved_ai.hover_shortcut.clone();
            let vt_spec = saved_ai.voice_typing_shortcut.clone();
            let vt_ctx_spec = saved_ai.voice_typing_context_shortcut.clone();
            let vt_enabled = saved_ai.voice_typing_enabled;
            let vt_mode = normalize_voice_typing_trigger_mode(&saved_ai.voice_typing_trigger_mode)
                .to_string();
            let bindings = app.state::<ShortcutBindings>();
            if let Err(err) = rebind_global_shortcuts(
                app.handle(),
                &bindings,
                &hover_spec,
                &vt_spec,
                &vt_ctx_spec,
                vt_enabled,
                &vt_mode,
                None,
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
            let display_vt_ctx = format_shortcut_display(&vt_ctx_spec);
            setup_controller.update_telemetry(|t| {
                t.global_shortcut = display_shortcut.clone();
                t.voice_typing_shortcut = display_vt.clone();
                t.voice_typing_context_shortcut = display_vt_ctx.clone();
                t.voice_typing_trigger_mode = vt_mode.clone();
            });

            // Forward Rust EventBus events directly into Tauri webview windows for live token & audio streaming,
            // dispatch native macOS notifications as `ai.backtext.desktop`,
            // and control the global non-activating Dictation HUD window over all apps (Word, Safari, etc.).
            let mut rx = setup_controller.events.subscribe();
            let app_handle_for_events = app.handle().clone();
            let hud_gen = Arc::new(AtomicU64::new(0));
            let hud_session_open = Arc::new(AtomicBool::new(false));
            tauri::async_runtime::spawn(async move {
                let mut last_dictation_shortcut_meta: Option<(String, String)> = None;
                loop {
                    match rx.recv().await {
                        Ok(ev) => {
                            if let BacktextEvent::NativeNotificationRequested {
                                ref title,
                                ref body,
                                ref meeting_id,
                                ref open_route,
                            } = ev
                            {
                                let mut builder = app_handle_for_events
                                    .notification()
                                    .builder()
                                    .title(title)
                                    .body(body);
                                if let Some(ref mid) = meeting_id {
                                    builder = builder.extra("meeting_id", mid.clone());
                                } else if let Some(ref route) = open_route {
                                    builder = builder.extra("open_route", route.clone());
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
                                    let still_active_or_starting = !active
                                        && app_handle_for_events
                                            .try_state::<AppController>()
                                            .map(|c| c.is_system_dictation_active_or_starting())
                                            .unwrap_or(false);
                                    if active || !still_active_or_starting {
                                        set_dictation_action_shortcuts(
                                            &app_handle_for_events,
                                            DictationKeys::for_state(active, status),
                                        );
                                    }
                                    if !active
                                        && !still_active_or_starting
                                        && status == "Abgebrochen"
                                    {
                                        send_modifier_watcher_cancel(&app_handle_for_events);
                                    }
                                    let next_gen = hud_gen.fetch_add(1, Ordering::SeqCst) + 1;
                                    let is_fresh_open =
                                        active && !hud_session_open.swap(true, Ordering::SeqCst);

                                    if let Some(hud) =
                                        app_handle_for_events.get_webview_window("dictation")
                                    {
                                        let hud_detail = app_handle_for_events
                                            .try_state::<AppController>()
                                            .and_then(|c| c.storage.get_ai_settings().ok())
                                            .map(|s| s.voice_typing_hud_detail)
                                            .unwrap_or_else(|| "minimal".to_string());
                                        let is_radial = hud_detail == "radial";
                                        let (logical_w, logical_h) =
                                            hud_geometry::hud_logical_size(&hud_detail);
                                        let _ = hud.set_content_protected(true);
                                        let _ = hud.set_focusable(false);
                                        #[cfg(not(target_os = "macos"))]
                                        let _ = hud.set_always_on_top(true);

                                        if !is_radial {
                                            if let Some(b) = app_handle_for_events
                                                .try_state::<ShortcutBindings>()
                                            {
                                                *b.radial_origin.lock() = None;
                                                if let Some(prev_task) =
                                                    b.radial_pointer_task.lock().take()
                                                {
                                                    prev_task.abort();
                                                }
                                            }
                                        }

                                        if is_fresh_open {
                                            let (target_area, cursor_log, primary_scale) =
                                                resolve_hud_target_area(&hud, None);

                                            // Always size BEFORE positioning in Logical points so AppKit
                                            // `setContentSize:` + `setFrameTopLeftPoint:` stay exact
                                            // across mixed-DPI and negative-coordinate multi-monitor setups.
                                            let _ = hud.set_size(tauri::Size::Logical(
                                                tauri::LogicalSize::new(logical_w, logical_h),
                                            ));

                                            if let Some(area) = target_area {
                                                let placement =
                                                    hud_geometry::compute_dictation_hud_placement(
                                                        &hud_detail,
                                                        area,
                                                        cursor_log,
                                                    );
                                                let _ = hud.set_position(tauri::Position::Logical(
                                                    tauri::LogicalPosition::new(
                                                        placement.x,
                                                        placement.y,
                                                    ),
                                                ));
                                                if is_radial {
                                                    if let Some(b) = app_handle_for_events
                                                        .try_state::<ShortcutBindings>()
                                                    {
                                                        let origin = RadialHudOrigin {
                                                            center_log_x: placement.center_x,
                                                            center_log_y: placement.center_y,
                                                            primary_scale,
                                                        };
                                                        *b.radial_origin.lock() = Some(origin);
                                                        if let Some(prev_task) =
                                                            b.radial_pointer_task.lock().take()
                                                        {
                                                            prev_task.abort();
                                                        }
                                                        // Stream global OS cursor deltas at ~60fps in logical points so
                                                        // macOS non-activating WKWebView gets instant live hover on any monitor/DPI.
                                                        let ptr_app = app_handle_for_events.clone();
                                                        let ptr_task = tauri::async_runtime::spawn(
                                                            async move {
                                                                let mut last_q: Option<(i32, i32)> =
                                                                    None;
                                                                loop {
                                                                    tokio::time::sleep(
                                                                        std::time::Duration::from_millis(16),
                                                                    )
                                                                    .await;
                                                                    let cur_origin = ptr_app
                                                                        .try_state::<ShortcutBindings>()
                                                                        .and_then(|st| {
                                                                            *st.radial_origin.lock()
                                                                        });
                                                                    let Some(cur_origin) = cur_origin else {
                                                                        break;
                                                                    };
                                                                    let Some(win) = ptr_app
                                                                        .get_webview_window(
                                                                            "dictation",
                                                                        )
                                                                    else {
                                                                        break;
                                                                    };
                                                                    if let Ok(cp) =
                                                                        win.cursor_position()
                                                                    {
                                                                        let (cx_log, cy_log) =
                                                                            hud_geometry::cursor_physical_to_logical(
                                                                                cp.x,
                                                                                cp.y,
                                                                                cur_origin.primary_scale,
                                                                            );
                                                                        let dx = cx_log
                                                                            - cur_origin
                                                                                .center_log_x;
                                                                        let dy = cy_log
                                                                            - cur_origin
                                                                                .center_log_y;
                                                                        let q = (
                                                                            dx.round() as i32,
                                                                            dy.round() as i32,
                                                                        );
                                                                        if last_q != Some(q) {
                                                                            last_q = Some(q);
                                                                            let _ = tauri::Emitter::emit_to(
                                                                                &ptr_app,
                                                                                "dictation",
                                                                                "backtext://radial-pointer",
                                                                                serde_json::json!({
                                                                                    "dx": dx,
                                                                                    "dy": dy
                                                                                }),
                                                                            );
                                                                        }
                                                                    }
                                                                }
                                                            },
                                                        );
                                                        *b.radial_pointer_task.lock() =
                                                            Some(ptr_task);
                                                    }
                                                }
                                            }
                                        }

                                        #[cfg(target_os = "macos")]
                                        show_macos_hud_without_activating(&hud);
                                        #[cfg(not(target_os = "macos"))]
                                        let _ = hud.show();
                                    }
                                    if !active && !still_active_or_starting {
                                        if let Some(b) =
                                            app_handle_for_events.try_state::<ShortcutBindings>()
                                        {
                                            if let Some(prev_task) =
                                                b.radial_pointer_task.lock().take()
                                            {
                                                prev_task.abort();
                                            }
                                        }
                                    }
                                    // Keep HUD visible while listening or transcribing; hide quickly on cancel or 1s after completion
                                    if !active
                                        && !still_active_or_starting
                                        && !status.contains("Transkribiert & bereinigt")
                                        && status != controller::VOICE_EDIT_WORKING_STATUS
                                    {
                                        hud_session_open.store(false, Ordering::SeqCst);
                                        if let Some(b) =
                                            app_handle_for_events.try_state::<ShortcutBindings>()
                                        {
                                            *b.radial_origin.lock() = None;
                                        }
                                        let delay_ms = if status == "Abgebrochen" {
                                            220
                                        } else if status
                                            .ends_with(controller::VOICE_EDIT_UNCHANGED_SUFFIX)
                                        {
                                            // Long enough to read why nothing was changed.
                                            2600
                                        } else if [
                                            "STT-Fehler",
                                            "Mikrofon-",
                                            "Kein aktives Mikrofon",
                                        ]
                                        .iter()
                                        .any(|reason| status.starts_with(reason))
                                        {
                                            2600
                                        } else {
                                            1000
                                        };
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
                                                    let _ = hud.emit("backtext://hud-hidden", ());
                                                    let _ = hud.hide();
                                                }
                                            }
                                        });
                                    }
                                }
                            }

                            // Auto-Add Words toast: 5 s non-activating pill with Undo. Any new dictation
                            // bumps `hud_gen` and thereby cancels the pending hide.
                            let show_auto_word_toast =
                                matches!(ev, BacktextEvent::DictationWordAutoAdded { .. })
                                    && !hud_session_open.load(Ordering::SeqCst)
                                    && !app_handle_for_events
                                        .try_state::<AppController>()
                                        .map(|c| c.is_dictation_active_or_starting())
                                        .unwrap_or(false);
                            if show_auto_word_toast {
                                if let Some(hud) =
                                    app_handle_for_events.get_webview_window("dictation")
                                {
                                    let toast_gen = hud_gen.fetch_add(1, Ordering::SeqCst) + 1;
                                    let style = hud_geometry::AUTO_WORD_TOAST;
                                    let (w, h) = hud_geometry::hud_logical_size(style);
                                    let anchor = match &ev {
                                        BacktextEvent::DictationWordAutoAdded { anchor, .. } => {
                                            anchor.map(|a| hud_geometry::LogicalRect {
                                                x: a.x,
                                                y: a.y,
                                                width: a.width,
                                                height: a.height,
                                            })
                                        }
                                        _ => None,
                                    };
                                    let focus = anchor.map(|a| {
                                        (a.x + a.width / 2.0, a.y + a.height / 2.0)
                                    });
                                    let (area, _, _) = resolve_hud_target_area(&hud, focus);
                                    let _ = hud.set_content_protected(true);
                                    let _ = hud.set_focusable(false);
                                    let _ = hud.set_size(tauri::Size::Logical(
                                        tauri::LogicalSize::new(w, h),
                                    ));
                                    if let Some(area) = area {
                                        let placement =
                                            hud_geometry::compute_auto_word_toast_placement(area, anchor);
                                        let _ = hud.set_position(tauri::Position::Logical(
                                            tauri::LogicalPosition::new(placement.x, placement.y),
                                        ));
                                    }
                                    #[cfg(target_os = "macos")]
                                    show_macos_hud_without_activating(&hud);
                                    #[cfg(not(target_os = "macos"))]
                                    let _ = hud.show();

                                    let handle_hide = app_handle_for_events.clone();
                                    let gen_ref = hud_gen.clone();
                                    tauri::async_runtime::spawn(async move {
                                        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                                        let dictating = handle_hide
                                            .try_state::<AppController>()
                                            .map(|c| c.is_dictation_active_or_starting())
                                            .unwrap_or(false);
                                        if gen_ref.load(Ordering::SeqCst) == toast_gen && !dictating
                                        {
                                            hide_dictation_hud(&handle_hide);
                                        }
                                    });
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

                            live_overlays::apply_event(&app_handle_for_events, &ev);

                            // Selective visibility-aware event routing so hidden WebViews
                            // (dictation HUD, hover overlay, tray-hidden main window) stay
                            // completely asleep instead of waking WKWebView on every tick.
                            if !matches!(
                                ev,
                                BacktextEvent::NativeNotificationRequested { .. }
                                    | BacktextEvent::McpToolInvoked(_)
                                    | BacktextEvent::LiveAssistUpdated(_)
                            ) {
                                // 1. Dictation HUD: only system voice-typing events, live mic levels while open, or shortcut changes
                                let send_to_dictation = match &ev {
                                    BacktextEvent::VoiceTypingStateChanged { mode, .. } => {
                                        mode == "system"
                                    }
                                    BacktextEvent::VoiceTypingAudioLevel { .. } => {
                                        hud_session_open.load(Ordering::SeqCst)
                                    }
                                    BacktextEvent::DictationWordAutoAdded { .. } => {
                                        show_auto_word_toast
                                    }
                                    BacktextEvent::DaemonTelemetryUpdated(tel) => {
                                        let next_meta = (
                                            tel.voice_typing_shortcut.clone(),
                                            tel.voice_typing_trigger_mode.clone(),
                                        );
                                        if last_dictation_shortcut_meta.as_ref() != Some(&next_meta)
                                        {
                                            last_dictation_shortcut_meta = Some(next_meta);
                                            true
                                        } else {
                                            false
                                        }
                                    }
                                    _ => false,
                                };
                                if send_to_dictation {
                                    let _ = app_handle_for_events.emit_to(
                                        "dictation",
                                        "backtext://event",
                                        &ev,
                                    );
                                }

                                // 2. Hover overlay: only when visible and only for chat/context events
                                if let Some(hover) =
                                    app_handle_for_events.get_webview_window("hover")
                                {
                                    if hover.is_visible().unwrap_or(false)
                                        && matches!(
                                            ev,
                                            BacktextEvent::ChatStreamDelta { .. }
                                                | BacktextEvent::VoiceTypingStateChanged { .. }
                                                | BacktextEvent::ContextSnapshotCaptured { .. }
                                                | BacktextEvent::CaptureStatusChanged(_)
                                        )
                                    {
                                        let _ = hover.emit("backtext://event", &ev);
                                    }
                                }

                                // 3. Main window: never forward dictation mic levels; suppress high-churn live-UI events while hidden in tray
                                if !matches!(ev, BacktextEvent::VoiceTypingAudioLevel { .. }) {
                                    if let Some(main_win) =
                                        app_handle_for_events.get_webview_window("main")
                                    {
                                        let main_visible = main_win.is_visible().unwrap_or(true);
                                        let suppress_while_hidden = matches!(
                                            ev,
                                            BacktextEvent::DaemonTelemetryUpdated(_)
                                                | BacktextEvent::ContextDiagnosticLogged(_)
                                                | BacktextEvent::RecordingAudioLevel { .. }
                                                | BacktextEvent::ContextSnapshotCaptured { .. }
                                                | BacktextEvent::ContextEpisodeUpdated(_)
                                                | BacktextEvent::CalendarSynced { .. }
                                        );
                                        if main_visible || !suppress_while_hidden {
                                            let _ = main_win.emit("backtext://event", &ev);
                                        }
                                    }
                                }
                            }
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                            // A lost event must never leave an overlay on the screen.
                            live_overlays::resync(&app_handle_for_events);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            // Start autonomous background capture, meeting detector & calendar sync loop
            let daemon_ctrl = setup_controller.clone();
            tauri::async_runtime::spawn(async move {
                daemon_loop::spawn_background_daemon(daemon_ctrl);
            });

            // Spawn embedded Streamable HTTP MCP & SSE server on localhost:39421 (or BACKTEXT_PORT)
            let mcp_port = std::env::var("BACKTEXT_PORT")
                .ok()
                .and_then(|v| v.parse::<u16>().ok())
                .unwrap_or_else(|| {
                    setup_controller
                        .storage
                        .get_mcp_policy()
                        .map(|p| p.http_port)
                        .unwrap_or(39421)
                });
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
            set_dock_icon_hidden,
            set_window_zoom,
            set_global_shortcut,
            set_voice_typing_shortcut,
            live_overlays::set_live_assist_shortcut,
            live_overlays::set_overlay_height,
            set_voice_typing_context_shortcut,
            set_voice_typing_trigger_mode,
            start_shortcut_recording,
            stop_shortcut_recording,
            file_commands::pick_media_file,
            file_commands::save_markdown_file,
            file_commands::print_window,
            file_commands::create_backup,
            file_commands::restore_backup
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
                    let _ = win.emit("backtext://window-shown", ());
                }
            }
            if let tauri::RunEvent::Exit = event {
                if let Some(ctrl) = app_handle.try_state::<AppController>() {
                    ctrl.clean_up_interrupted_import();
                }
                let _ = tauri::async_runtime::block_on(tokio::time::timeout(
                    std::time::Duration::from_millis(500),
                    async {
                        backtext_ai::stop_crispasr_server().await;
                        backtext_ai::stop_whisper_server().await;
                    },
                ));
                backtext_ai::kill_own_crispasr_servers();
            }
            let _ = (&app_handle, &event);
        });
}

#[cfg(test)]
mod dictation_keys_tests {
    use super::*;

    #[test]
    fn escape_stays_available_while_selected_text_is_edited() {
        let keys = DictationKeys::for_state;
        assert_eq!(keys(true, "Diktat · Notes"), DictationKeys::EnterAndEscape);
        assert_eq!(
            keys(false, controller::VOICE_EDIT_WORKING_STATUS),
            DictationKeys::Escape
        );
        for status in [
            "Transkribiert & bereinigt…",
            "Auswahl geändert",
            "Abgebrochen",
        ] {
            assert_eq!(keys(false, status), DictationKeys::Off, "{status}");
        }
    }
}
