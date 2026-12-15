import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { CloudSyncStateResponse, McpClientConfigSnippets, McpGovernancePolicy } from '../types';

const mockCallRpc = vi.fn();

vi.mock('../lib/ipc', () => ({
  callRpc: (...args: unknown[]) => mockCallRpc(...args),
}));

import { McpAndPrivacyView } from '../views/McpAndPrivacyView';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const BASE_POLICY: McpGovernancePolicy = {
  enabled: true,
  http_port: 39421,
  allow_live_context: true,
  allow_raw_transcripts: false,
  allow_screenshare_ocr: false,
  allow_clipboard: false,
  allow_agent_writeback: false,
  max_history_days: 90,
};

const BASE_SNIPPETS: McpClientConfigSnippets = {
  stdio_binary_path: '/Applications/backtext.app/Contents/MacOS/backtext-mcp',
  streamable_http_url: 'http://127.0.0.1:39421/mcp',
  claude_desktop_json: '{}',
  cursor_mcp_json: '{}',
  claude_code_cli: 'claude mcp add backtext',
};

function makeSyncState(overrides?: Partial<CloudSyncStateResponse>): CloudSyncStateResponse {
  return {
    settings: {
      enabled: false,
      server_url: '',
      allow_insecure_http: false,
      sync_interval_secs: 60,
      max_history_days: 90,
      device_name: 'MacBook Pro',
      include_meetings: true,
      include_transcripts: false,
      include_screenshare_ocr: false,
      include_tasks: true,
      include_persons: true,
      include_profile: true,
      include_recipes: true,
      include_dictations: false,
      include_context_snapshots: false,
      include_clipboard: false,
    },
    has_sync_token: false,
    status: {
      state: 'disabled',
      last_synced_at: null,
      last_attempt_at: null,
      last_content_hash: null,
      last_server_url: null,
      last_payload_bytes: 0,
      last_counts: null,
      last_error: null,
    },
    preview_counts: {
      meetings: 4,
      transcript_segments: 0,
      screenshare_frames: 0,
      context_tasks: 2,
      persons: 3,
      dictations: 0,
      context_snapshots: 0,
      context_episodes: 0,
      clipboard_items: 0,
      recipes: 5,
      folders: 1,
      vocabulary: 2,
      learned_preferences: 1,
    },
    hermes_config_yaml:
      'mcp_servers:\n  backtext:\n    url: "https://sync.example.com/mcp"\n    headers:\n      Authorization: "Bearer ${BACKTEXT_MCP_TOKEN}"',
    ...overrides,
  };
}

async function flushPromises() {
  await act(async () => {
    await Promise.resolve();
    await Promise.resolve();
  });
}

function setInputValue(el: HTMLInputElement, value: string) {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, 'value')?.set;
  setter?.call(el, value);
  el.dispatchEvent(new Event('input', { bubbles: true }));
  el.dispatchEvent(new Event('change', { bubbles: true }));
}

describe('CloudSyncSection inside McpAndPrivacyView', () => {
  afterEach(() => {
    mockCallRpc.mockReset();
    document.body.innerHTML = '';
  });

  it('loads state on tab click, disables dependent checkboxes, saves, tests, syncs, and wipes with two-step confirmation', async () => {
    const initial = makeSyncState();
    const saved = makeSyncState({
      has_sync_token: true,
      settings: {
        ...initial.settings,
        enabled: true,
        server_url: 'https://sync.example.com',
        include_meetings: false,
        include_transcripts: false,
        include_screenshare_ocr: false,
      },
      status: { ...initial.status, state: 'idle' },
    });
    const synced = makeSyncState({
      ...saved,
      status: {
        ...saved.status,
        state: 'synced',
        last_synced_at: '2026-12-15T09:00:00Z',
        last_payload_bytes: 2048,
      },
    });
    const purged = makeSyncState({
      ...saved,
      settings: { ...saved.settings, enabled: false },
      status: { ...initial.status, state: 'disabled' },
    });

    mockCallRpc.mockImplementation(async (cmd: string) => {
      switch (cmd) {
        case 'get_cloud_sync_state':
          return initial;
        case 'save_cloud_sync_settings':
          return saved;
        case 'test_cloud_sync_connection':
          return {
            ok: true,
            message: 'Verbindung erfolgreich (backtext-sync-server v1.9.10).',
            server_version: '1.9.10',
            has_replica: false,
            last_synced_at: null,
            latency_ms: 42,
          };
        case 'trigger_cloud_sync_now':
          return {
            ok: true,
            skipped: false,
            unchanged: false,
            compressed_bytes: 2048,
            raw_bytes: 8192,
            counts: synced.preview_counts,
            state: synced,
          };
        case 'purge_cloud_sync_remote':
          return purged;
        default:
          throw new Error(`Unexpected RPC: ${cmd}`);
      }
    });

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);

    act(() => {
      root.render(
        <McpAndPrivacyView
          lang="de"
          policy={BASE_POLICY}
          snippets={BASE_SNIPPETS}
          auditLogs={[]}
          onSavePolicy={async () => {}}
        />,
      );
    });

    // Does not call get_cloud_sync_state while on default 'policy' tab.
    expect(mockCallRpc).not.toHaveBeenCalled();

    const syncTabBtn = container.querySelector<HTMLButtonElement>('#mcp-subtab-sync');
    expect(syncTabBtn).not.toBeNull();
    act(() => {
      syncTabBtn!.click();
    });
    await flushPromises();

    expect(mockCallRpc).toHaveBeenCalledWith('get_cloud_sync_state', {});
    expect(container.querySelector('#cloud-sync-hermes-snippet')?.textContent).toContain(
      '${BACKTEXT_MCP_TOKEN}',
    );

    // Toggling include_meetings off disables transcripts & screenshare OCR toggles.
    const meetingsToggle = container.querySelector<HTMLInputElement>(
      '#cloud-sync-cat-include_meetings',
    )!;
    const transcriptsToggle = container.querySelector<HTMLInputElement>(
      '#cloud-sync-cat-include_transcripts',
    )!;
    const ocrToggle = container.querySelector<HTMLInputElement>(
      '#cloud-sync-cat-include_screenshare_ocr',
    )!;
    expect(transcriptsToggle.disabled).toBe(false);
    act(() => {
      meetingsToggle.click();
    });
    expect(transcriptsToggle.disabled).toBe(true);
    expect(ocrToggle.disabled).toBe(true);

    // Fill URL, token, enable, and save; token input clears after save.
    const urlInput = container.querySelector<HTMLInputElement>('#cloud-sync-server-url')!;
    const tokenInput = container.querySelector<HTMLInputElement>('#cloud-sync-token')!;
    const enabledToggle = container.querySelector<HTMLInputElement>('#cloud-sync-enabled')!;
    const secret = 'sync_token_0123456789abcdef0123456789';
    act(() => {
      setInputValue(urlInput, 'https://sync.example.com');
      setInputValue(tokenInput, secret);
      enabledToggle.click();
    });

    act(() => {
      container.querySelector<HTMLButtonElement>('#cloud-sync-save-btn')!.click();
    });
    await flushPromises();

    expect(mockCallRpc).toHaveBeenCalledWith('save_cloud_sync_settings', {
      settings: expect.objectContaining({
        enabled: true,
        server_url: 'https://sync.example.com',
        include_meetings: false,
        include_transcripts: false,
        include_screenshare_ocr: false,
      }),
      syncToken: secret,
      clearSyncToken: undefined,
    });
    expect(container.querySelector<HTMLInputElement>('#cloud-sync-token')!.value).toBe('');
    expect(container.textContent).not.toContain(secret);

    // Test connection.
    act(() => {
      container.querySelector<HTMLButtonElement>('#cloud-sync-test-btn')!.click();
    });
    await flushPromises();
    expect(mockCallRpc).toHaveBeenCalledWith('test_cloud_sync_connection', {
      serverUrl: 'https://sync.example.com',
      allowInsecureHttp: false,
      syncToken: undefined,
    });
    expect(container.querySelector('#cloud-sync-test-result')?.textContent).toContain('42 ms');

    // Sync now.
    act(() => {
      container.querySelector<HTMLButtonElement>('#cloud-sync-now-btn')!.click();
    });
    await flushPromises();
    expect(mockCallRpc).toHaveBeenCalledWith('trigger_cloud_sync_now', { force: false });
    expect(container.querySelector('#cloud-sync-status-pill')?.textContent).toBe('Synchronisiert');

    // Two-step purge confirmation (no window.confirm).
    act(() => {
      container.querySelector<HTMLButtonElement>('#cloud-sync-purge-btn')!.click();
    });
    expect(mockCallRpc).not.toHaveBeenCalledWith('purge_cloud_sync_remote', {});

    act(() => {
      container.querySelector<HTMLButtonElement>('#cloud-sync-purge-confirm-btn')!.click();
    });
    await flushPromises();
    expect(mockCallRpc).toHaveBeenCalledWith('purge_cloud_sync_remote', {});
    expect(container.querySelector('#cloud-sync-status-pill')?.textContent).toBe('Deaktiviert');

    act(() => {
      root.unmount();
    });
  });
});
