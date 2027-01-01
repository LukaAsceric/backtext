import React, { useEffect, useRef, useState } from 'react';
import {
  Upload,
  FileSpreadsheet,
  FileJson,
  FileText,
  FolderArchive,
  CheckCircle2,
  AlertTriangle,
  Sparkles,
  X,
  ArrowRight,
  HardDrive,
  Loader2,
} from 'lucide-react';
import type {
  GranolaImportFile,
  GranolaImportProgressPayload,
  GranolaImportResult,
  Language,
  MeetingFolder,
} from '../types';

interface GranolaImportModalProps {
  lang: Language;
  open: boolean;
  folders: MeetingFolder[];
  localGranolaCacheDetected?: boolean;
  importProgress?: GranolaImportProgressPayload | null;
  onClose: () => void;
  onImportFiles: (
    files: GranolaImportFile[],
    targetFolderId: string | null,
  ) => Promise<GranolaImportResult>;
  onImportLocalCache: (targetFolderId: string | null) => Promise<GranolaImportResult>;
  onOpenMeeting?: (meetingId: string) => void;
}

function yieldToPaint(): Promise<void> {
  return new Promise((resolve) => {
    if (typeof window !== 'undefined' && typeof window.requestAnimationFrame === 'function') {
      window.requestAnimationFrame(() => window.setTimeout(resolve, 0));
    } else {
      setTimeout(resolve, 0);
    }
  });
}

function arrayBufferToBase64(buf: ArrayBuffer): string {
  const bytes = new Uint8Array(buf);
  let binary = '';
  const chunkSize = 0x8000;
  for (let i = 0; i < bytes.length; i += chunkSize) {
    binary += String.fromCharCode(...bytes.subarray(i, i + chunkSize));
  }
  return btoa(binary);
}

async function readSelectedFiles(
  fileList: FileList | File[],
  onFileRead?: (index: number, total: number, fileName: string) => void,
): Promise<GranolaImportFile[]> {
  const arr = Array.from(fileList);
  const out: GranolaImportFile[] = [];
  for (let i = 0; i < arr.length; i++) {
    const f = arr[i];
    onFileRead?.(i + 1, arr.length, f.name);
    await yieldToPaint();
    const lower = f.name.toLowerCase();
    if (lower.endsWith('.zip')) {
      const buf = await f.arrayBuffer();
      out.push({
        name: f.name,
        content_base64: arrayBufferToBase64(buf),
        content_utf8: null,
      });
    } else {
      const text = await f.text();
      out.push({
        name: f.name,
        content_utf8: text,
        content_base64: null,
      });
    }
  }
  return out;
}

export const GranolaImportModal: React.FC<GranolaImportModalProps> = ({
  lang,
  open,
  folders,
  localGranolaCacheDetected = false,
  importProgress = null,
  onClose,
  onImportFiles,
  onImportLocalCache,
  onOpenMeeting,
}) => {
  const inputRef = useRef<HTMLInputElement | null>(null);
  const [targetFolderId, setTargetFolderId] = useState<string>('');
  const [dragging, setDragging] = useState(false);
  const [busy, setBusy] = useState(false);
  const [localPhaseMsg, setLocalPhaseMsg] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open || busy) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key !== 'Escape' || e.defaultPrevented) return;
      e.preventDefault();
      onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [open, busy, onClose]);
  const [result, setResult] = useState<GranolaImportResult | null>(null);

  if (!open) return null;

  const handleFiles = async (fileList: FileList | File[]) => {
    if (!fileList || fileList.length === 0) return;
    setBusy(true);
    setError(null);
    setResult(null);
    setLocalPhaseMsg(
      lang === 'de'
        ? `Lese ${fileList.length} Datei${fileList.length === 1 ? '' : 'en'}…`
        : `Reading ${fileList.length} file${fileList.length === 1 ? '' : 's'}…`,
    );
    try {
      await yieldToPaint();
      const payload = await readSelectedFiles(fileList, (idx, total, fileName) => {
        setLocalPhaseMsg(
          lang === 'de'
            ? `Lese Datei ${idx}/${total}: ${fileName}`
            : `Reading file ${idx}/${total}: ${fileName}`,
        );
      });
      setLocalPhaseMsg(
        lang === 'de'
          ? 'Starte Granola-Import im Hintergrund…'
          : 'Starting Granola import in background…',
      );
      await yieldToPaint();
      const res = await onImportFiles(payload, targetFolderId || null);
      setResult(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
      setLocalPhaseMsg(null);
      if (inputRef.current) {
        inputRef.current.value = '';
      }
    }
  };

  const handleLocalCache = async () => {
    setBusy(true);
    setError(null);
    setResult(null);
    setLocalPhaseMsg(
      lang === 'de'
        ? 'Lese lokalen Granola-Cache…'
        : 'Reading local Granola cache…',
    );
    try {
      await yieldToPaint();
      const res = await onImportLocalCache(targetFolderId || null);
      setResult(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setBusy(false);
      setLocalPhaseMsg(null);
    }
  };

  const progressPct = Math.max(
    4,
    Math.min(100, importProgress?.progress_pct ?? (busy ? 5 : 0)),
  );
  const progressMessage =
    importProgress?.message ||
    localPhaseMsg ||
    (lang === 'de' ? 'Importiere Granola-Meetings…' : 'Importing Granola meetings…');

  return (
    <div
      className="granola-modal-backdrop"
      id="granola-import-modal"
      onClick={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <div className="granola-modal-card" role="dialog" aria-modal="true">
        <div className="granola-modal-header">
          <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
            <span className="granola-import-badge">
              <Upload size={15} />
            </span>
            <div>
              <h2 style={{ margin: 0, fontSize: 16, fontWeight: 700, letterSpacing: '-0.015em' }}>
                {lang === 'de' ? 'Granola-Export importieren' : 'Import Granola Export'}
              </h2>
              <p style={{ margin: '2px 0 0', fontSize: 12, color: 'var(--text-secondary)' }}>
                {lang === 'de'
                  ? 'Notizen, KI-Zusammenfassungen, Transkripte, Ordner & Teilnehmer direkt übernehmen.'
                  : 'Bring over your notes, AI summaries, transcripts, folders, and attendees.'}
              </p>
            </div>
          </div>
          <button
            type="button"
            id="granola-import-close-btn"
            className="icon-ghost-btn"
            style={{ opacity: 1 }}
            disabled={busy}
            onClick={onClose}
            aria-label={lang === 'de' ? 'Schließen' : 'Close'}
          >
            <X size={16} />
          </button>
        </div>

        {/* Supported format pills */}
        <div className="granola-format-pills">
          <span className="granola-format-pill">
            <FileSpreadsheet size={12} /> CSV-Export
          </span>
          <span className="granola-format-pill">
            <FileJson size={12} /> JSON / cache-v3.json
          </span>
          <span className="granola-format-pill">
            <FileText size={12} /> Markdown (.md)
          </span>
          <span className="granola-format-pill">
            <FolderArchive size={12} /> ZIP-Archiv
          </span>
        </div>

        {/* Optional target folder */}
        <label style={{ display: 'flex', flexDirection: 'column', gap: 5, fontSize: 12.2, fontWeight: 600 }}>
          {lang === 'de' ? 'Zusätzlicher Zielordner (optional)' : 'Additional target folder (optional)'}
          <select
            id="granola-target-folder-select"
            className="select-field"
            value={targetFolderId}
            disabled={busy}
            onChange={(e) => setTargetFolderId(e.target.value)}
          >
            <option value="">
              {lang === 'de'
                ? 'Ordner automatisch aus Export übernehmen'
                : 'Auto-create folders from export'}
            </option>
            {folders.map((f) => (
              <option key={f.id} value={f.id}>
                {f.name}
              </option>
            ))}
          </select>
        </label>

        {/* Dropzone */}
        <div
          id="granola-dropzone"
          className={`granola-dropzone ${dragging ? 'is-dragging' : ''} ${busy ? 'is-busy' : ''}`}
          onDragOver={(e) => {
            e.preventDefault();
            if (!busy) setDragging(true);
          }}
          onDragLeave={() => setDragging(false)}
          onDrop={(e) => {
            e.preventDefault();
            setDragging(false);
            if (!busy && e.dataTransfer.files?.length) {
              void handleFiles(e.dataTransfer.files);
            }
          }}
          onClick={() => !busy && inputRef.current?.click()}
        >
          <input
            ref={inputRef}
            id="granola-file-input"
            type="file"
            multiple
            accept=".csv,.json,.md,.markdown,.txt,.zip"
            style={{ display: 'none' }}
            onChange={(e) => {
              if (e.target.files?.length) {
                void handleFiles(e.target.files);
              }
            }}
          />
          {busy ? (
            <Loader2 size={22} className="spin-icon" style={{ color: 'var(--accent-sage)' }} />
          ) : (
            <Upload size={22} style={{ color: 'var(--accent-sage)' }} />
          )}
          <div style={{ fontWeight: 600, fontSize: 13.5 }}>
            {busy
              ? lang === 'de'
                ? 'Import läuft im Hintergrund…'
                : 'Importing in background…'
              : lang === 'de'
                ? 'Dateien hierher ziehen oder auswählen'
                : 'Drop Granola export files here or browse'}
          </div>
          <div style={{ fontSize: 11.8, color: 'var(--text-secondary)' }}>
            {lang === 'de'
              ? 'Granola → Settings → Profile → Generate CSV · oder .md / .json / .zip (Mehrfachauswahl möglich)'
              : 'Granola → Settings → Profile → Generate CSV · or .md / .json / .zip (multi-select supported)'}
          </div>
        </div>

        {/* Live Non-Blocking Import Progress Card */}
        {busy && (
          <div className="granola-progress-card" id="granola-import-progress" aria-live="polite">
            <div className="granola-progress-top">
              <span className="granola-progress-msg">
                <Loader2 size={13} className="spin-icon" style={{ color: 'var(--accent-sage)', flexShrink: 0 }} />
                <span>{progressMessage}</span>
              </span>
              <span className="mono-ts" style={{ color: 'var(--accent-sage)', fontWeight: 600, flexShrink: 0 }}>
                {progressPct}%
              </span>
            </div>
            <div className="granola-progress-track">
              <div
                className="granola-progress-fill"
                style={{ width: `${progressPct}%` }}
              />
            </div>
            <div className="granola-progress-meta">
              {importProgress?.current_title ? (
                <span className="granola-progress-title" title={importProgress.current_title}>
                  {importProgress.current_title}
                </span>
              ) : (
                <span className="granola-progress-title">
                  {lang === 'de' ? 'Verarbeite Einträge & Suchindex…' : 'Processing entries & search index…'}
                </span>
              )}
              {importProgress && importProgress.total_meetings > 0 && (
                <span className="mono-ts" style={{ flexShrink: 0 }}>
                  {importProgress.current_meeting}/{importProgress.total_meetings}
                  {importProgress.imported_segments > 0
                    ? ` · ${importProgress.imported_segments} ${lang === 'de' ? 'Seg.' : 'seg.'}`
                    : ''}
                  {importProgress.skipped_duplicates > 0
                    ? ` · ${importProgress.skipped_duplicates} ${lang === 'de' ? 'Dupl.' : 'dup.'}`
                    : ''}
                </span>
              )}
            </div>
          </div>
        )}

        {/* 1-Click Local Granola Desktop Cache Detection (macOS) */}
        {localGranolaCacheDetected && (
          <div className="granola-local-cache-box">
            <div style={{ display: 'flex', alignItems: 'center', gap: 9, minWidth: 0 }}>
              <HardDrive size={16} style={{ color: 'var(--accent-sage)', flexShrink: 0 }} />
              <div style={{ minWidth: 0 }}>
                <div style={{ fontSize: 12.8, fontWeight: 600 }}>
                  {lang === 'de'
                    ? 'Lokale Granola-App erkannt'
                    : 'Local Granola App Detected'}
                </div>
                <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                  {lang === 'de'
                    ? 'Direkt aus dem lokalen Granola-Cache auf diesem Mac importieren.'
                    : 'Import directly from the local Granola cache on this Mac.'}
                </div>
              </div>
            </div>
            <button
              type="button"
              id="granola-import-local-cache-btn"
              className="btn btn-primary"
              disabled={busy}
              onClick={() => void handleLocalCache()}
            >
              {busy ? <Loader2 size={13} className="spin-icon" /> : <Sparkles size={13} />}
              {busy
                ? lang === 'de'
                  ? 'Importiert…'
                  : 'Importing…'
                : lang === 'de'
                  ? 'Direkt importieren'
                  : 'Import Now'}
            </button>
          </div>
        )}

        {/* Error Feedback */}
        {error && (
          <div className="granola-import-feedback is-error" id="granola-import-error">
            <AlertTriangle size={15} style={{ flexShrink: 0 }} />
            <span>{error}</span>
          </div>
        )}

        {/* Success Summary */}
        {result && (
          <div className="granola-import-feedback is-success" id="granola-import-result">
            <div style={{ display: 'flex', alignItems: 'flex-start', gap: 9, flex: 1 }}>
              <CheckCircle2
                size={16}
                style={{ color: 'var(--accent-sage)', marginTop: 1, flexShrink: 0 }}
              />
              <div style={{ display: 'flex', flexDirection: 'column', gap: 3 }}>
                <strong style={{ fontSize: 13 }}>
                  {lang === 'de'
                    ? `${result.imported_meetings} Meeting${result.imported_meetings === 1 ? '' : 's'} importiert`
                    : `${result.imported_meetings} meeting${result.imported_meetings === 1 ? '' : 's'} imported`}
                </strong>
                <span style={{ fontSize: 12, color: 'var(--text-secondary)' }}>
                  {result.imported_segments}{' '}
                  {lang === 'de' ? 'Transkript-Segmente' : 'transcript segments'}
                  {result.folders_created > 0
                    ? ` · ${result.folders_created} ${
                        lang === 'de'
                          ? result.folders_created === 1
                            ? 'neuer Ordner'
                            : 'neue Ordner'
                          : result.folders_created === 1
                            ? 'new folder'
                            : 'new folders'
                      }`
                    : ''}
                  {result.persons_linked > 0
                    ? ` · ${result.persons_linked} ${lang === 'de' ? 'Teilnehmer verknüpft' : 'attendees linked'}`
                    : ''}
                  {result.skipped_duplicates > 0
                    ? ` · ${result.skipped_duplicates} ${lang === 'de' ? 'Duplikate übersprungen' : 'duplicates skipped'}`
                    : ''}
                </span>
                {result.warnings.length > 0 && (
                  <div style={{ fontSize: 11.5, color: 'var(--accent-ochre)', marginTop: 2 }}>
                    {result.warnings.slice(0, 3).join(' · ')}
                  </div>
                )}
              </div>
            </div>
            {result.imported_meeting_ids.length > 0 && onOpenMeeting && (
              <button
                type="button"
                id="granola-open-imported-btn"
                className="btn btn-primary"
                style={{ whiteSpace: 'nowrap' }}
                onClick={() => {
                  onOpenMeeting(result.imported_meeting_ids[0]);
                  onClose();
                }}
              >
                {lang === 'de' ? 'Öffnen' : 'Open'}
                <ArrowRight size={13} />
              </button>
            )}
          </div>
        )}

        <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginTop: 2 }}>
          <span style={{ fontSize: 11.5, color: 'var(--text-tertiary)' }}>
            {lang === 'de'
              ? 'Duplikate werden beim erneuten Import automatisch übersprungen.'
              : 'Duplicates are automatically skipped on re-import.'}
          </span>
          <button
            type="button"
            className="btn"
            disabled={busy}
            onClick={onClose}
          >
            {lang === 'de' ? 'Fertig' : 'Done'}
          </button>
        </div>
      </div>
    </div>
  );
};
