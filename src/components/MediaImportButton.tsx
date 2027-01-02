import React, { useState } from 'react';
import { FileAudio } from 'lucide-react';
import type { Language } from '../types';
import { isTauriRuntime } from '../lib/ipc';

export const MediaImportButton: React.FC<{
  lang: Language;
  disabled: boolean;
  onImport: () => Promise<void>;
}> = ({ lang, disabled, onImport }) => {
  const [choosing, setChoosing] = useState(false);
  // The native file dialog only exists in the desktop app
  if (!isTauriRuntime()) return null;
  const label =
    lang === 'de' ? 'Audio- oder Videodatei importieren' : 'Import audio or video file';
  return (
    <button
      type="button"
      id="import-media-btn"
      className="mini-btn media-import-btn"
      title={label}
      aria-label={label}
      disabled={disabled || choosing}
      onClick={async () => {
        setChoosing(true);
        try {
          await onImport();
        } finally {
          setChoosing(false);
        }
      }}
    >
      <FileAudio size={12} />
    </button>
  );
};
