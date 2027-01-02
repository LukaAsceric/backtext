import React, { useEffect, useRef, useState } from 'react';
import { Trash2, X } from 'lucide-react';
import type { Language, TrashItem } from '../types';

interface TrashUndoToastProps {
  lang: Language;
  item: TrashItem;
  onUndo: (item: TrashItem) => void;
  onDismiss: () => void;
}

const VISIBLE_MS = 8000;

/** Shown after deleting a meeting or contact. Waits while the pointer or focus is on it. */
export const TrashUndoToast: React.FC<TrashUndoToastProps> = ({ lang, item, onUndo, onDismiss }) => {
  const de = lang === 'de';
  const [held, setHeld] = useState(false);
  const dismissRef = useRef(onDismiss);
  useEffect(() => {
    dismissRef.current = onDismiss;
  });
  useEffect(() => {
    if (held) return;
    const timer = window.setTimeout(() => dismissRef.current(), VISIBLE_MS);
    return () => window.clearTimeout(timer);
  }, [held, item.id]);

  return (
    <div
      id="trash-undo-toast"
      className="trash-undo-toast"
      role="status"
      onMouseEnter={() => setHeld(true)}
      onMouseLeave={() => setHeld(false)}
      onFocus={() => setHeld(true)}
      onBlur={() => setHeld(false)}
    >
      <Trash2 size={14} />
      <span className="trash-undo-text">
        {de ? `Im Papierkorb: ${item.title}` : `Moved to trash: ${item.title}`}
      </span>
      <button type="button" id="trash-undo-btn" onClick={() => onUndo(item)}>
        {de ? 'Rückgängig' : 'Undo'}
      </button>
      <button type="button" aria-label={de ? 'Schliessen' : 'Close'} onClick={onDismiss}>
        <X size={13} />
      </button>
    </div>
  );
};
