import React, { useEffect, useRef, useState } from 'react';
import { Check, MoreHorizontal } from 'lucide-react';
import type { Language } from '../types';

export interface MeetingMenuItem {
  id: string;
  label: string;
  icon: React.ReactNode;
  onSelect: () => void;
  disabled?: boolean;
  /** Nur für Einträge, die eine Ansicht ein- und ausschalten. */
  checked?: boolean;
  /** Trennlinie vor diesem Eintrag. */
  separated?: boolean;
}

/** „⋯“-Menü im Meeting-Kopf: seltene Aktionen, damit die Leiste ruhig bleibt. */
export const MeetingMoreMenu: React.FC<{ lang: Language; items: MeetingMenuItem[] }> = ({
  lang,
  items,
}) => {
  const [open, setOpen] = useState(false);
  const rootRef = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);

  useEffect(() => {
    if (!open) return;
    const entries = () =>
      Array.from(
        rootRef.current?.querySelectorAll<HTMLButtonElement>('.meeting-more-item:not(:disabled)') ??
          [],
      );
    entries()[0]?.focus();

    const onPointerDown = (e: PointerEvent) => {
      if (!rootRef.current?.contains(e.target as Node)) setOpen(false);
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Tab') {
        setOpen(false);
        return;
      }
      const list = entries();
      const at = list.indexOf(document.activeElement as HTMLButtonElement);
      if (e.key === 'Escape') {
        setOpen(false);
        triggerRef.current?.focus();
      } else if (e.key === 'ArrowDown') {
        list[(at + 1) % list.length]?.focus();
      } else if (e.key === 'ArrowUp') {
        list[(at <= 0 ? list.length : at) - 1]?.focus();
      } else {
        return;
      }
      e.preventDefault();
      e.stopPropagation();
    };
    document.addEventListener('pointerdown', onPointerDown);
    document.addEventListener('keydown', onKeyDown, true);
    return () => {
      document.removeEventListener('pointerdown', onPointerDown);
      document.removeEventListener('keydown', onKeyDown, true);
    };
  }, [open]);

  const label = lang === 'de' ? 'Weitere Aktionen' : 'More actions';

  return (
    <div className="meeting-more" ref={rootRef}>
      <button
        ref={triggerRef}
        type="button"
        id="meeting-more-btn"
        className={`mini-btn meeting-icon-btn ${open ? 'active-choice' : ''}`}
        title={label}
        aria-label={label}
        aria-haspopup="menu"
        aria-expanded={open}
        onClick={() => setOpen((v) => !v)}
      >
        <MoreHorizontal size={15} />
      </button>
      {open && (
        <div className="meeting-more-menu" id="meeting-more-menu" role="menu" aria-label={label}>
          {items.map((item) => (
            <React.Fragment key={item.id}>
              {item.separated && <div className="meeting-more-separator" role="separator" />}
              <button
                type="button"
                id={item.id}
                className="meeting-more-item"
                role={item.checked === undefined ? 'menuitem' : 'menuitemcheckbox'}
                aria-checked={item.checked}
                disabled={item.disabled}
                onClick={() => {
                  setOpen(false);
                  triggerRef.current?.focus();
                  item.onSelect();
                }}
              >
                {item.icon}
                <span>{item.label}</span>
                {item.checked && <Check size={13} className="meeting-more-check" />}
              </button>
            </React.Fragment>
          ))}
        </div>
      )}
    </div>
  );
};
