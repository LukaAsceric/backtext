import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { ContextTimelineView } from '../views/ContextTimelineView';
import type { ContextDiagnosticEntry, DaemonTelemetry, PermissionStatus } from '../types';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_PERMS: PermissionStatus = {
  platform: 'macos',
  accessibility_granted: true,
  screen_capture_granted: true,
  microphone_granted: true,
  calendar_granted: true,
  idle_seconds: 2,
  screen_locked: false,
};

const BASE_TELEMETRY: DaemonTelemetry = {
  loop_running: true,
  poll_interval_secs: 4,
  ticks_processed: 42,
  snapshots_accepted: 8,
  snapshots_filtered: 5,
  last_window_app: 'Google Chrome',
  last_window_title: 'PR #28 — GitHub',
  last_tick_at: new Date().toISOString(),
  meeting_detector_phase: 'idle',
  db_encrypted: true,
  keychain_backend: 'macOS Keychain',
  autostart_enabled: false,
  global_shortcut: '⌥ Space',
  voice_typing_shortcut: '⌥⇧ D',
  demo_data_present: false,
  whisper_cli_detected: false,
  whisper_server_detected: false,
  persistent_signing_ready: true,
};

const SAMPLE_DIAGNOSTICS: ContextDiagnosticEntry[] = [
  {
    id: 'diag_1',
    timestamp: '2026-12-11T13:20:08Z',
    source: 'window',
    decision: 'accepted',
    app_name: 'Google Chrome',
    app_bundle_id: 'com.google.Chrome',
    window_title: 'Architecture RFC — GitHub',
    browser_url: null,
    url_status: 'missing_automation_or_unavailable',
    extraction_method: 'vision_ocr',
    ax_char_count: 24,
    final_char_count: 680,
    ocr_triggered: true,
    ocr_reason: 'ran_8s_sparse_ax',
    dwell_ms: 8000,
    relevance_score: 0.84,
    redacted_secrets_count: 1,
    reason: 'Erfasst (Score 84 %, 680 Zeichen)',
  },
  {
    id: 'diag_2',
    timestamp: '2026-12-11T13:20:04Z',
    source: 'window',
    decision: 'blocked_by_privacy',
    app_name: '1Password',
    app_bundle_id: 'com.1password.1password',
    window_title: null,
    browser_url: null,
    url_status: 'redacted',
    extraction_method: 'none',
    ax_char_count: 0,
    final_char_count: 0,
    ocr_triggered: false,
    ocr_reason: 'skipped_privacy_blocked',
    dwell_ms: 4000,
    relevance_score: null,
    redacted_secrets_count: 0,
    reason: 'Blockierte App-Regel: 1Password',
  },
  {
    id: 'diag_3',
    timestamp: '2026-12-11T13:20:00Z',
    source: 'clipboard',
    decision: 'accepted',
    app_name: 'Cursor',
    app_bundle_id: '',
    window_title: 'Zwischenablage (code_snippet)',
    browser_url: null,
    url_status: 'not_browser',
    extraction_method: 'none',
    ax_char_count: 120,
    final_char_count: 120,
    ocr_triggered: false,
    ocr_reason: null,
    dwell_ms: 0,
    relevance_score: 0.72,
    redacted_secrets_count: 0,
    reason: 'Zwischenablage erfasst (code_snippet, 120 Zeichen)',
  },
  {
    id: 'diag_4',
    timestamp: '2026-12-11T13:20:12Z',
    source: 'window',
    decision: 'accepted',
    app_name: 'Firefox',
    app_bundle_id: 'org.mozilla.firefox',
    window_title: 'PR #29 — GitHub',
    browser_url: null,
    url_status: 'unavailable_ax_browser',
    extraction_method: 'vision_ocr',
    ax_char_count: 18,
    final_char_count: 820,
    ocr_triggered: true,
    ocr_reason: 'ran_4s_sparse_ax',
    dwell_ms: 4000,
    relevance_score: 0.91,
    redacted_secrets_count: 0,
    reason: 'Erfasst (Score 91 %, 820 Zeichen)',
  },
  {
    id: 'diag_5',
    timestamp: '2026-12-11T13:20:16Z',
    source: 'window',
    decision: 'accepted',
    app_name: 'Notizen',
    app_bundle_id: 'com.apple.Notes',
    window_title: 'Urlaubsplanung',
    browser_url: null,
    url_status: 'not_browser',
    extraction_method: 'accessibility',
    ax_char_count: 420,
    final_char_count: 420,
    ocr_triggered: false,
    ocr_reason: 'skipped_ax_sufficient_gte_120',
    dwell_ms: 4000,
    relevance_score: 0.82,
    redacted_secrets_count: 0,
    reason: 'Erfasst (Score 82 %, 420 Zeichen)',
  },
];

afterEach(() => {
  vi.restoreAllMocks();
});

describe('ContextTimelineView Live Diagnostics tab', () => {
  it('displays KPI summary, Automation URL warning only for AppleScript browsers, 4s OCR reason, filters entries, copies JSON report, and clears log', async () => {
    const onClearDiagnostics = vi.fn().mockResolvedValue(undefined);
    const writeTextMock = vi.fn().mockResolvedValue(undefined);
    Object.defineProperty(navigator, 'clipboard', {
      value: { writeText: writeTextMock },
      configurable: true,
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <ContextTimelineView
          lang="de"
          captureStatus={{ mode: 'active' }}
          telemetry={BASE_TELEMETRY}
          permissions={BASE_PERMS}
          episodes={[]}
          snapshots={[]}
          clipboard={[]}
          diagnostics={SAMPLE_DIAGNOSTICS}
          onRefresh={vi.fn().mockResolvedValue(undefined)}
          onOpenSettings={vi.fn()}
          onClearDiagnostics={onClearDiagnostics}
          onPurgeRecent={vi.fn().mockResolvedValue(undefined)}
          onCaptureSample={vi.fn().mockResolvedValue({})}
          onPreviewScrubber={vi.fn().mockResolvedValue({
            blocked: false,
            block_reason: null,
            scrubbed_text: '',
            redacted_secrets_count: 0,
            relevance_score: 0.5,
            matched_project: null,
          })}
        />,
      );
    });

    expect(container.querySelector('#context-tab-diagnostics')).toBeNull();
    act(() => {
      container.querySelector<HTMLButtonElement>('#context-expert-toggle')?.click();
    });
    const diagTab = container.querySelector<HTMLButtonElement>('#context-tab-diagnostics');
    expect(diagTab).not.toBeNull();
    expect(diagTab?.textContent).toContain('Live-Diagnose');
    expect(diagTab?.textContent).toContain('(5)');

    act(() => {
      diagTab?.click();
    });

    expect(container.querySelector('#context-diagnostics-panel')).not.toBeNull();
    const summaryText = container.querySelector('#context-diagnostics-summary')?.textContent ?? '';
    expect(summaryText).toContain('Erfasst: 4');
    expect(summaryText).toContain('Privacy blockiert: 1');
    expect(summaryText).toContain('OCR ausgelöst: 2');
    expect(summaryText).toContain('Zwischenablage: 1');

    // Browser missing URL warning highlights ONLY Google Chrome, never Firefox or Notizen
    const urlWarn = container.querySelector('#diagnostics-browser-url-warning');
    expect(urlWarn).not.toBeNull();
    expect(urlWarn?.textContent).toContain('Google Chrome');
    expect(urlWarn?.textContent).not.toContain('Firefox');
    expect(urlWarn?.textContent).not.toContain('Notizen');
    expect(urlWarn?.textContent).toContain('Automation');

    // All 5 rows visible initially
    expect(container.querySelectorAll('[data-diag-decision]').length).toBe(5);

    // Filter to Privacy Blocked -> shows only 1Password with redacted privacy message & pre-OCR block
    act(() => {
      container.querySelector<HTMLButtonElement>('#diag-filter-blocked')?.click();
    });
    const blockedRows = container.querySelectorAll('[data-diag-decision]');
    expect(blockedRows.length).toBe(1);
    expect(blockedRows[0].textContent).toContain('1Password');
    expect(blockedRows[0].textContent).toContain('Privacy Gate vor Screenshot');
    expect(blockedRows[0].textContent).toContain('Datenschutzgründen ausgeblendet');

    // Filter to OCR -> shows Google Chrome (8s) + Firefox (4s OCR label)
    act(() => {
      container.querySelector<HTMLButtonElement>('#diag-filter-ocr')?.click();
    });
    const ocrRows = container.querySelectorAll('[data-diag-decision]');
    expect(ocrRows.length).toBe(2);
    expect(ocrRows[0].textContent).toContain('Google Chrome');
    expect(ocrRows[0].textContent).toContain('AX: 24 Z.');
    expect(ocrRows[0].textContent).toContain('Final: 680 Z.');
    expect(ocrRows[1].textContent).toContain('Firefox');
    expect(ocrRows[1].textContent).toContain('OCR ausgelöst (4 s, AX < 120 Zeichen)');

    // Copy report copies structured JSON payload
    await act(async () => {
      container.querySelector<HTMLButtonElement>('#copy-diagnostics-report-btn')?.click();
    });
    expect(writeTextMock).toHaveBeenCalledTimes(1);
    const copiedJson = JSON.parse(writeTextMock.mock.calls[0][0] as string) as {
      summary: { accepted: number; blocked: number; browsersMissingUrl: string[] };
      entries: ContextDiagnosticEntry[];
    };
    expect(copiedJson.summary.accepted).toBe(4);
    expect(copiedJson.summary.blocked).toBe(1);
    expect(copiedJson.summary.browsersMissingUrl).toEqual(['Google Chrome']);
    expect(copiedJson.entries).toHaveLength(5);

    // Clear log invokes callback
    await act(async () => {
      container.querySelector<HTMLButtonElement>('#clear-diagnostics-btn')?.click();
    });
    expect(onClearDiagnostics).toHaveBeenCalledTimes(1);

    act(() => root.unmount());
    container.remove();
  });
});
