export const UI_ZOOM_STORAGE_KEY = 'backtext-ui-zoom';
export const UI_ZOOM_MIN = 0.75;
export const UI_ZOOM_MAX = 1.5;
export const UI_ZOOM_STEP = 0.1;

export type UiZoomAction = 'in' | 'out' | 'reset';

export function clampUiZoom(value: number): number {
  if (!Number.isFinite(value)) return 1;
  const clamped = Math.min(UI_ZOOM_MAX, Math.max(UI_ZOOM_MIN, value));
  return Math.round(clamped * 100) / 100;
}

export function loadStoredUiZoom(): number {
  if (typeof window === 'undefined') return 1;
  try {
    const raw = window.localStorage.getItem(UI_ZOOM_STORAGE_KEY);
    if (!raw) return 1;
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) ? clampUiZoom(parsed) : 1;
  } catch {
    return 1;
  }
}

export function saveStoredUiZoom(zoom: number): void {
  if (typeof window === 'undefined') return;
  try {
    window.localStorage.setItem(UI_ZOOM_STORAGE_KEY, String(clampUiZoom(zoom)));
  } catch {
    // Ignore storage access failures in restricted environments
  }
}

export function resolveUiZoomKeyAction(
  e: Pick<KeyboardEvent, 'metaKey' | 'ctrlKey' | 'altKey' | 'shiftKey' | 'key' | 'code'>,
): UiZoomAction | null {
  if (!(e.metaKey || e.ctrlKey) || e.altKey) return null;
  if (e.key === '+' || e.key === '=' || e.code === 'NumpadAdd') {
    return 'in';
  }
  if (e.key === '-' || e.key === '_' || e.code === 'NumpadSubtract') {
    return 'out';
  }
  if ((e.key === '0' || e.code === 'Digit0' || e.code === 'Numpad0') && !e.shiftKey) {
    return 'reset';
  }
  return null;
}

export function computeNextUiZoom(current: number, action: UiZoomAction): number {
  if (action === 'reset') return 1;
  const delta = action === 'in' ? UI_ZOOM_STEP : -UI_ZOOM_STEP;
  return clampUiZoom(current + delta);
}
