import React from 'react';
import { X } from 'lucide-react';
import type { Language, MediaImportState } from '../types';
import { isImportRunning } from '../hooks/useMediaImport';

const STAGE_LABELS: Record<string, [string, string]> = {
  converting: ['Wird umgewandelt', 'Converting'],
  transcribing: ['Wird transkribiert', 'Transcribing'],
  summarizing: ['Wird zusammengefasst', 'Summarizing'],
};

/** One line below the meeting list header: progress of the running import, or why it failed. */
export const MediaImportProgress: React.FC<{
  lang: Language;
  state: MediaImportState | null;
  onCancel: () => void;
  onDismiss: () => void;
}> = ({ lang, state, onCancel, onDismiss }) => {
  const de = lang === 'de';
  if (state?.stage === 'error') {
    return (
      <div id="media-import-progress" className="media-import-line">
        <span className="media-import-error" role="alert">
          {state.error || (de ? 'Import fehlgeschlagen.' : 'Import failed.')}
        </span>
        <button
          type="button"
          id="media-import-dismiss-btn"
          className="mini-btn"
          title={de ? 'Schließen' : 'Close'}
          aria-label={de ? 'Schließen' : 'Close'}
          onClick={onDismiss}
        >
          <X size={11} />
        </button>
      </div>
    );
  }
  if (!state || !isImportRunning(state)) return null;
  return (
    <div id="media-import-progress" className="media-import-line">
      <span className="media-import-text" role="status" title={state.file_name}>
        {STAGE_LABELS[state.stage][de ? 0 : 1]} · {state.progress_pct}
        {de ? ' %' : '%'}
        <span className="media-import-file">{state.file_name}</span>
      </span>
      <button type="button" id="media-import-cancel-btn" className="mini-btn" onClick={onCancel}>
        {de ? 'Abbrechen' : 'Cancel'}
      </button>
    </div>
  );
};
