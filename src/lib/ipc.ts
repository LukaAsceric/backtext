import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import type { BacktextRealtimeEvent } from '../types';
import type { RpcArgsTuple, RpcCommand, RpcResult } from './rpcContract';

declare global {
  interface Window {
    __TAURI_INTERNALS__?: unknown;
  }
}

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && Boolean(window.__TAURI_INTERNALS__);
}

/**
 * Initiates native macOS window dragging (or double-click maximize) when clicking
 * directly on any empty top-chrome / titlebar area without intercepting interactive controls.
 */
export function handleTitlebarMouseDown(e: {
  button: number;
  detail: number;
  target: EventTarget | null;
}): void {
  if (!isTauriRuntime()) return;
  if (e.button !== 0) return;
  const target = e.target as HTMLElement | null;
  if (
    target &&
    typeof target.closest === 'function' &&
    target.closest(
      'button, a, input, select, textarea, label, [role="button"], [contenteditable="true"], .no-window-drag',
    )
  ) {
    return;
  }
  try {
    const win = getCurrentWindow();
    if (e.detail === 2) {
      void win.toggleMaximize();
    } else {
      void win.startDragging();
    }
  } catch {
    // Ignore when running outside native Tauri window context
  }
}

export async function callRpc<K extends RpcCommand>(
  cmd: K,
  ...rest: RpcArgsTuple<K>
): Promise<RpcResult<K>> {
  const args = (rest[0] ?? {}) as Record<string, unknown>;
  if (isTauriRuntime()) {
    return await invoke<RpcResult<K>>('backtext_rpc', { cmd, args });
  }

  const response = await fetch(`/api/invoke/${encodeURIComponent(cmd)}`, {
    method: 'POST',
    headers: { 'Content-Type': 'application/json' },
    body: JSON.stringify(args),
  });
  let payload: { ok?: boolean; error?: string; data?: unknown } | null;
  try {
    payload = (await response.json()) as { ok?: boolean; error?: string; data?: unknown };
  } catch {
    throw new Error(`RPC ${cmd} failed (HTTP ${response.status})`);
  }
  if (!response.ok || !payload?.ok) {
    throw new Error(payload?.error || `RPC ${cmd} failed (HTTP ${response.status})`);
  }
  return payload.data as RpcResult<K>;
}

export async function toggleNativeHoverOverlay(): Promise<boolean> {
  if (isTauriRuntime()) {
    return await invoke<boolean>('toggle_hover_overlay');
  }
  return false;
}

export async function hideNativeHoverOverlay(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<void>('hide_hover_overlay');
  }
}

export function subscribeHoverShown(handler: () => void): () => void {
  if (!isTauriRuntime()) return () => {};
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen('backtext://hover-shown', () => {
    if (!disposed) handler();
  })
    .then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    unlistenFn?.();
    unlistenFn = null;
  };
}

export function subscribeHudHidden(handler: () => void): () => void {
  if (!isTauriRuntime()) return () => {};
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen('backtext://hud-hidden', () => {
    if (!disposed) handler();
  })
    .then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    unlistenFn?.();
    unlistenFn = null;
  };
}

export function subscribeMainWindowShown(handler: () => void): () => void {
  if (!isTauriRuntime()) return () => {};
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen('backtext://window-shown', () => {
    if (!disposed) handler();
  })
    .then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    unlistenFn?.();
    unlistenFn = null;
  };
}

export function subscribeOpenMeeting(handler: (meetingId: string) => void): () => void {
  if (!isTauriRuntime()) return () => {};
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen<{ meeting_id?: string }>('backtext://open-meeting', (event) => {
    if (disposed) return;
    const id = event.payload?.meeting_id;
    if (id) handler(id);
  })
    .then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    unlistenFn?.();
    unlistenFn = null;
  };
}

export function subscribeOpenRoute(handler: (route: string) => void): () => void {
  if (!isTauriRuntime()) return () => {};
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen<{ route?: string }>('backtext://open-route', (event) => {
    if (disposed) return;
    const route = event.payload?.route;
    if (route) handler(route);
  })
    .then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    unlistenFn?.();
    unlistenFn = null;
  };
}

/** Opens the native file dialog. Returns null when it was closed without a choice or outside Tauri. */
export async function pickMediaFile(): Promise<string | null> {
  if (!isTauriRuntime()) return null;
  return await invoke<string | null>('pick_media_file');
}

export async function setNativeAutostart(enabled: boolean): Promise<boolean> {
  if (isTauriRuntime()) {
    return await invoke<boolean>('set_autostart_enabled', { enabled });
  }
  return enabled;
}

export async function setNativeHideDockIcon(hidden: boolean): Promise<boolean> {
  if (isTauriRuntime()) {
    return await invoke<boolean>('set_dock_icon_hidden', { hidden });
  }
  const res = await callRpc('set_hide_dock_icon', { hidden });
  return res.hidden;
}

export async function setNativeWindowZoom(scale: number): Promise<number> {
  const clamped = Math.max(0.75, Math.min(1.5, Math.round(scale * 100) / 100));
  if (isTauriRuntime()) {
    return await invoke<number>('set_window_zoom', { scale: clamped });
  }
  if (typeof document !== 'undefined') {
    document.documentElement.style.zoom = String(clamped);
  }
  return clamped;
}

/** Asks where to save and writes the file. False when the user cancels. */
export async function saveMarkdownFile(title: string, content: string): Promise<boolean> {
  if (isTauriRuntime()) {
    return (await invoke<string | null>('save_markdown_file', { title, content })) !== null;
  }
  const url = URL.createObjectURL(new Blob([content], { type: 'text/markdown' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = `${title.replace(/[/\\:*?"<>|]/g, '-')}.md`;
  link.click();
  window.setTimeout(() => URL.revokeObjectURL(url), 1000);
  return true;
}

/** WKWebView ignores `window.print()`, so the desktop app prints through the native side. */
export async function printWindow(): Promise<void> {
  if (isTauriRuntime()) {
    await invoke<void>('print_window');
  } else {
    window.print();
  }
}

/** Returns the path of the backup, or null when the user cancels. Desktop app only. */
export async function createBackup(password: string): Promise<string | null> {
  return await invoke<string | null>('create_backup', { password });
}

/** Restarts the app after a successful restore. False when the user cancels. Desktop app only. */
export async function restoreBackup(password: string): Promise<boolean> {
  return await invoke<boolean>('restore_backup', { password });
}

export async function setNativeGlobalShortcut(shortcut: string): Promise<string> {
  if (isTauriRuntime()) {
    return await invoke<string>('set_global_shortcut', { shortcut });
  }
  const res = await callRpc('set_hover_shortcut', {
    shortcut,
  });
  return res.display;
}

export async function setNativeVoiceTypingShortcut(shortcut: string): Promise<string> {
  if (isTauriRuntime()) {
    return await invoke<string>('set_voice_typing_shortcut', { shortcut });
  }
  const res = await callRpc('set_voice_typing_shortcut', {
    shortcut,
  });
  return res.display;
}

export async function setNativeVoiceTypingContextShortcut(shortcut: string): Promise<string> {
  if (isTauriRuntime()) {
    return await invoke<string>('set_voice_typing_context_shortcut', { shortcut });
  }
  const res = await callRpc('set_voice_typing_context_shortcut', {
    shortcut,
  });
  return res.display;
}

/** Global shortcuts of the live answer help exist only in the desktop app. */
export async function setLiveAssistShortcut(
  slot: 'answer' | 'cheat_sheet',
  shortcut: string,
): Promise<string> {
  if (!isTauriRuntime()) throw new Error('Nur in der Desktop-App verfügbar.');
  return await invoke<string>('set_live_assist_shortcut', { slot, shortcut });
}

/** Fits the calling overlay window to its content. */
export function setOverlayHeight(height: number): void {
  if (isTauriRuntime()) void invoke('set_overlay_height', { height }).catch(() => {});
}

export async function setNativeVoiceTypingTriggerMode(
  mode: 'toggle' | 'hold',
): Promise<'toggle' | 'hold'> {
  if (isTauriRuntime()) {
    const res = await invoke<string>('set_voice_typing_trigger_mode', { mode });
    return res === 'hold' ? 'hold' : 'toggle';
  }
  const res = await callRpc('set_voice_typing_trigger_mode', { mode });
  return res.mode === 'hold' ? 'hold' : 'toggle';
}

/**
 * Subscribes to real-time backend events (`ChatStreamDelta`, `DaemonTelemetryUpdated`,
 * `ModelDownloadProgress`, `CalendarSynced`) over Tauri native events or HTTP SSE (`/api/events`).
 */
export function subscribeBacktextEvents(
  handler: (ev: BacktextRealtimeEvent) => void,
): () => void {
  if (isTauriRuntime()) {
    let disposed = false;
    let unlistenFn: (() => void) | null = null;
    listen<BacktextRealtimeEvent>('backtext://event', (event) => {
      if (!disposed) handler(event.payload);
    })
      .then((unlisten) => {
        if (disposed) {
          unlisten();
        } else {
          unlistenFn = unlisten;
        }
      })
      .catch(() => {});
    return () => {
      disposed = true;
      unlistenFn?.();
      unlistenFn = null;
    };
  }

  if (typeof EventSource !== 'undefined') {
    const es = new EventSource('/api/events');
    es.onmessage = (msg) => {
      try {
        const parsed = JSON.parse(msg.data) as BacktextRealtimeEvent;
        handler(parsed);
      } catch {
        // Ignore keepalive heartbeats
      }
    };
    return () => es.close();
  }

  return () => {};
}

export interface ShortcutRecorderModifierState {
  fn_key: boolean;
  option: boolean;
  command: boolean;
  control: boolean;
  shift: boolean;
  left_option?: boolean;
  right_option?: boolean;
  left_command?: boolean;
  right_command?: boolean;
  left_control?: boolean;
  right_control?: boolean;
  left_shift?: boolean;
  right_shift?: boolean;
}

export async function startNativeShortcutRecording(): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>('start_shortcut_recording');
}

export async function stopNativeShortcutRecording(): Promise<void> {
  if (!isTauriRuntime()) return;
  await invoke<void>('stop_shortcut_recording');
}

export async function subscribeShortcutRecorderModifiers(
  handler: (state: ShortcutRecorderModifierState) => void,
): Promise<() => void> {
  if (!isTauriRuntime()) return () => {};
  return await listen<ShortcutRecorderModifierState>(
    'shortcut-recorder-modifiers',
    (event) => handler(event.payload),
  );
}

export interface RadialPointerDelta {
  dx: number;
  dy: number;
}

export function subscribeRadialPointer(
  handler: (pos: RadialPointerDelta) => void,
): () => void {
  if (!isTauriRuntime()) return () => {};
  let disposed = false;
  let unlistenFn: (() => void) | null = null;
  listen<RadialPointerDelta>('backtext://radial-pointer', (event) => {
    if (disposed) return;
    const payload = event.payload;
    if (
      payload &&
      typeof payload.dx === 'number' &&
      typeof payload.dy === 'number' &&
      Number.isFinite(payload.dx) &&
      Number.isFinite(payload.dy)
    ) {
      handler(payload);
    }
  })
    .then((unlisten) => {
      if (disposed) {
        unlisten();
      } else {
        unlistenFn = unlisten;
      }
    })
    .catch(() => {});
  return () => {
    disposed = true;
    unlistenFn?.();
    unlistenFn = null;
  };
}


