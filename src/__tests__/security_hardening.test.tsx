import { act } from 'react';
import { createRoot } from 'react-dom/client';
import { describe, expect, it, vi, afterEach } from 'vitest';

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const { listenMock } = vi.hoisted(() => ({
  listenMock: vi.fn(),
}));

vi.mock('@tauri-apps/api/event', () => ({
  listen: listenMock,
}));

import { FormattedMarkdown } from '../components/FormattedMarkdown';
import { markdownToNoteHtml } from '../components/RichNotepad';
import { subscribeBacktextEvents } from '../lib/ipc';

afterEach(() => {
  delete (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
  listenMock.mockReset();
});

describe('frontend security and lifecycle hardening', () => {
  it('blocks SVG data URIs and external URLs in FormattedMarkdown while allowing raster data URIs', () => {
    const sample = [
      '![Safe PNG](data:image/png;base64,iVBORw0KGgo=)',
      '![Bad SVG](data:image/svg+xml;base64,PHN2ZyBvbmxvYWQ9YWxlcnQoMSk+)',
      '![Tracking Pixel](https://evil.example.com/pixel.png)',
    ].join('\n');

    const container = document.createElement('div');
    document.body.appendChild(container);
    const root = createRoot(container);
    act(() => {
      root.render(<FormattedMarkdown text={sample} />);
    });
    const imgs = Array.from(container.querySelectorAll<HTMLImageElement>('img'));
    expect(imgs).toHaveLength(1);
    expect(imgs[0]?.getAttribute('src')).toBe('data:image/png;base64,iVBORw0KGgo=');
    act(() => {
      root.unmount();
    });
    container.remove();
  });

  it('escapes single quotes and strips unsafe image URIs in markdownToNoteHtml', () => {
    const html = markdownToNoteHtml(
      [
        "O'Reilly's quote",
        '![SVG](data:image/svg+xml;base64,PHN2Zz4=)',
        '![External](https://evil.example.com/x.png)',
        '![Ok](data:image/webp;base64,UklGRh4=)',
      ].join('\n'),
    );

    expect(html).toContain('O&#39;Reilly&#39;s quote');
    expect(html).not.toContain('image/svg+xml');
    expect(html).not.toContain('evil.example.com');
    expect(html).toContain('data:image/webp;base64,UklGRh4=');
  });

  it('immediately calls Tauri unlisten if unsubscribed before listen() resolves', async () => {
    (window as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
    const unlistenSpy = vi.fn();
    let resolveListen: ((fn: () => void) => void) | null = null;
    listenMock.mockImplementation(
      () =>
        new Promise<() => void>((resolve) => {
          resolveListen = resolve;
        }),
    );

    const dispose = subscribeBacktextEvents(() => {});
    dispose();
    expect(resolveListen).not.toBeNull();
    resolveListen!(unlistenSpy);
    await Promise.resolve();

    expect(unlistenSpy).toHaveBeenCalledTimes(1);
  });
});
