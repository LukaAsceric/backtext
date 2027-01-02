import React, { useEffect, useRef, useState } from 'react';
import { Check, Copy, FileDown, Printer, Share } from 'lucide-react';
import type { Language } from '../types';
import { copyDocument, preparePrint, type ExportDocument } from '../lib/meetingExport';
import { printWindow, saveMarkdownFile } from '../lib/ipc';

interface MeetingExportMenuProps {
  lang: Language;
  /** Built on demand, so a long transcript costs nothing until it is exported. */
  buildDocument: () => ExportDocument;
}

type Status = { kind: 'done' | 'error'; text: string } | null;

/** Copy, Markdown and PDF for AI notes or transcript. */
export const MeetingExportMenu: React.FC<MeetingExportMenuProps> = ({ lang, buildDocument }) => {
  const de = lang === 'de';
  const [open, setOpen] = useState(false);
  const [status, setStatus] = useState<Status>(null);
  const rootRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    rootRef.current?.querySelector<HTMLButtonElement>('[role="menuitem"]')?.focus();
    const onPointerDown = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener('pointerdown', onPointerDown);
    return () => document.removeEventListener('pointerdown', onPointerDown);
  }, [open]);

  useEffect(() => {
    if (!status) return;
    const timer = window.setTimeout(() => setStatus(null), status.kind === 'done' ? 2500 : 6000);
    return () => window.clearTimeout(timer);
  }, [status]);

  /** `action` returns false when the user cancelled the system dialog. */
  const run = async (doneText: string, action: () => Promise<boolean | void>) => {
    setOpen(false);
    buttonRef.current?.focus();
    try {
      if ((await action()) !== false) setStatus({ kind: 'done', text: doneText });
    } catch (err) {
      const reason = err instanceof Error ? err.message : String(err);
      setStatus({ kind: 'error', text: `${de ? 'Hat nicht geklappt' : 'That did not work'}: ${reason}` });
    }
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (!open) return;
    const items = Array.from(
      rootRef.current?.querySelectorAll<HTMLButtonElement>('[role="menuitem"]') ?? [],
    );
    const index = items.indexOf(document.activeElement as HTMLButtonElement);
    if (e.key === 'Escape') {
      setOpen(false);
      buttonRef.current?.focus();
    } else if (e.key === 'ArrowDown') {
      items[(index + 1) % items.length]?.focus();
    } else if (e.key === 'ArrowUp') {
      items[(index - 1 + items.length) % items.length]?.focus();
    } else if (e.key === 'Tab') {
      setOpen(false);
      return;
    } else {
      return;
    }
    e.preventDefault();
    e.stopPropagation();
  };

  return (
    <div className="meeting-export" ref={rootRef} onKeyDown={onKeyDown}>
      <button
        ref={buttonRef}
        type="button"
        id="meeting-export-btn"
        className="mini-btn meeting-export-btn"
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        {status?.kind === 'done' ? <Check size={11} /> : <Share size={11} />}
        {status?.kind === 'done' ? status.text : de ? 'Exportieren' : 'Export'}
      </button>
      <span className="chat-visually-hidden" role="status">
        {status?.kind === 'done' ? status.text : ''}
      </span>
      {status?.kind === 'error' && (
        <div className="meeting-export-error" role="alert">
          {status.text}
        </div>
      )}
      {open && (
        <div className="meeting-export-menu" role="menu" aria-label={de ? 'Exportieren' : 'Export'}>
          <button
            type="button"
            role="menuitem"
            id="meeting-export-copy"
            onClick={() => void run(de ? 'Kopiert' : 'Copied', () => copyDocument(buildDocument()))}
          >
            <Copy size={13} />
            {de ? 'Kopieren' : 'Copy'}
          </button>
          <button
            type="button"
            role="menuitem"
            id="meeting-export-markdown"
            onClick={() =>
              void run(de ? 'Gesichert' : 'Saved', async () => {
                const doc = buildDocument();
                return saveMarkdownFile(doc.title, doc.markdown);
              })
            }
          >
            <FileDown size={13} />
            {de ? 'Als Markdown sichern…' : 'Save as Markdown…'}
          </button>
          <button
            type="button"
            role="menuitem"
            id="meeting-export-pdf"
            onClick={() =>
              void run('', async () => {
                preparePrint(buildDocument());
                await printWindow();
                return false;
              })
            }
          >
            <Printer size={13} />
            {de ? 'Drucken oder als PDF sichern…' : 'Print or save as PDF…'}
          </button>
        </div>
      )}
    </div>
  );
};
