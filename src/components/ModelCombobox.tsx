import React, { useEffect, useMemo, useRef, useState } from 'react';
import { Check, ChevronDown, RefreshCw, Search, X } from 'lucide-react';

interface ModelComboboxProps {
  id?: string;
  value: string;
  options: string[];
  placeholder?: string;
  loading?: boolean;
  emptyLabel?: string;
  onChange: (nextValue: string) => void;
  onRefresh?: () => Promise<void> | void;
  refreshLabel?: string;
}

/**
 * Searchable + scrollable Combobox for selecting provider LLM models.
 * Users can scroll through the full fetched/preset model catalog, search by substring,
 * navigate via ArrowUp/ArrowDown/Enter/Escape, or confirm any custom model ID.
 */
export const ModelCombobox: React.FC<ModelComboboxProps> = ({
  id = 'llm-model-input',
  value,
  options,
  placeholder = 'Modell suchen oder ID eingeben…',
  loading = false,
  emptyLabel = 'Kein passendes Modell gefunden',
  onChange,
  onRefresh,
  refreshLabel = 'Modelle abrufen',
}) => {
  const containerRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const inputRef = useRef<HTMLInputElement>(null);

  const [open, setOpen] = useState(false);
  const [query, setQuery] = useState('');
  const [isFiltering, setIsFiltering] = useState(false);
  const [activeIndex, setActiveIndex] = useState(0);

  // Close popover on outside click
  useEffect(() => {
    const onPointerDown = (e: MouseEvent) => {
      if (containerRef.current && !containerRef.current.contains(e.target as Node)) {
        setOpen(false);
        setIsFiltering(false);
        setQuery('');
      }
    };
    document.addEventListener('mousedown', onPointerDown);
    return () => document.removeEventListener('mousedown', onPointerDown);
  }, []);

  const filteredOptions = useMemo(() => {
    const q = isFiltering ? query.trim().toLowerCase() : '';
    if (!q) return options;
    const tokens = q.split(/\s+/).filter(Boolean);
    return options.filter((opt) => {
      const low = opt.toLowerCase();
      return tokens.every((tok) => low.includes(tok));
    });
  }, [options, query, isFiltering]);

  // Keep activeIndex in bounds when filtered list changes
  useEffect(() => {
    setActiveIndex(0);
  }, [query, options.length, open]);

  // Scroll highlighted option into view when navigating with keyboard
  useEffect(() => {
    if (!open || !listRef.current) return;
    const item = listRef.current.querySelector<HTMLElement>(`[data-combo-idx="${activeIndex}"]`);
    if (item) {
      item.scrollIntoView({ block: 'nearest' });
    }
  }, [activeIndex, open]);

  const inputDisplayValue = isFiltering ? query : value;

  const commitSelection = (nextModel: string) => {
    const clean = nextModel.trim();
    if (clean) {
      onChange(clean);
    }
    setOpen(false);
    setIsFiltering(false);
    setQuery('');
  };

  const handleKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (!open) {
        setOpen(true);
        return;
      }
      setActiveIndex((prev) =>
        filteredOptions.length === 0 ? 0 : Math.min(prev + 1, filteredOptions.length - 1),
      );
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (!open) {
        setOpen(true);
        return;
      }
      setActiveIndex((prev) => Math.max(prev - 1, 0));
    } else if (e.key === 'Enter') {
      if (open && filteredOptions[activeIndex]) {
        e.preventDefault();
        commitSelection(filteredOptions[activeIndex]);
      } else if (isFiltering && query.trim()) {
        e.preventDefault();
        commitSelection(query.trim());
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      setOpen(false);
      setIsFiltering(false);
      setQuery('');
    }
  };

  const trimmedQuery = isFiltering ? query.trim() : '';
  const showCustomCreate =
    trimmedQuery.length > 0 &&
    !options.some((o) => o.toLowerCase() === trimmedQuery.toLowerCase());

  return (
    <div className="model-combobox" ref={containerRef}>
      <div className="model-combobox-row">
        <div className={`model-combobox-input-wrap ${open ? 'open' : ''}`}>
          <Search size={13} className="model-combobox-icon" />
          <input
            ref={inputRef}
            id={id}
            role="combobox"
            aria-expanded={open}
            aria-autocomplete="list"
            aria-controls={`${id}-listbox`}
            className="model-combobox-input"
            value={inputDisplayValue}
            placeholder={placeholder}
            onFocus={() => {
              setOpen(true);
            }}
            onChange={(e) => {
              const next = e.target.value;
              setIsFiltering(true);
              setQuery(next);
              onChange(next);
              if (!open) setOpen(true);
            }}
            onKeyDown={handleKeyDown}
          />
          {isFiltering && query && (
            <button
              type="button"
              className="model-combobox-icon-btn"
              title="Suche leeren"
              onClick={() => {
                setQuery('');
                setIsFiltering(false);
                inputRef.current?.focus();
              }}
            >
              <X size={12} />
            </button>
          )}
          <button
            type="button"
            className="model-combobox-icon-btn"
            aria-label="Modellliste umschalten"
            onClick={() => {
              const nextOpen = !open;
              setOpen(nextOpen);
              if (nextOpen) {
                setIsFiltering(false);
                setQuery('');
                inputRef.current?.focus();
              }
            }}
          >
            <ChevronDown
              size={14}
              style={{
                transform: open ? 'rotate(180deg)' : 'none',
                transition: 'transform 140ms ease',
              }}
            />
          </button>
        </div>

        {onRefresh && (
          <button
            type="button"
            id="fetch-provider-models-btn"
            className="btn"
            style={{ whiteSpace: 'nowrap', flexShrink: 0 }}
            disabled={loading}
            onClick={async () => {
              await onRefresh();
              setOpen(true);
              setIsFiltering(false);
              setQuery('');
            }}
          >
            <RefreshCw size={13} className={loading ? 'spin-icon' : ''} />
            {loading ? 'Lade…' : refreshLabel}
          </button>
        )}
      </div>

      {open && (
        <div className="model-combobox-popover" id={`${id}-listbox`} role="listbox">
          <div className="model-combobox-meta">
            <span>
              {isFiltering && trimmedQuery
                ? `${filteredOptions.length} von ${options.length} Modellen`
                : `${options.length} Modelle verfügbar — tippen zum Filtern oder scrollen`}
            </span>
          </div>

          <div className="model-combobox-list" ref={listRef}>
            {filteredOptions.length === 0 ? (
              <div className="model-combobox-empty">{emptyLabel}</div>
            ) : (
              filteredOptions.map((opt, idx) => {
                const isSelected = opt === value;
                const isHighlighted = idx === activeIndex;
                return (
                  <button
                    key={opt}
                    type="button"
                    role="option"
                    aria-selected={isSelected}
                    data-combo-idx={idx}
                    className={`model-combobox-option ${isSelected ? 'selected' : ''} ${
                      isHighlighted ? 'highlighted' : ''
                    }`}
                    onMouseEnter={() => setActiveIndex(idx)}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      commitSelection(opt);
                    }}
                  >
                    <span className="model-combobox-option-label">{opt}</span>
                    {isSelected && <Check size={13} style={{ color: 'var(--accent-sage)', flexShrink: 0 }} />}
                  </button>
                );
              })
            )}

            {showCustomCreate && (
              <button
                type="button"
                role="option"
                aria-selected={false}
                className="model-combobox-option custom"
                onMouseDown={(e) => {
                  e.preventDefault();
                  commitSelection(trimmedQuery);
                }}
              >
                <span className="model-combobox-option-label">
                  Eigene Modell-ID übernehmen: <strong>{trimmedQuery}</strong>
                </span>
              </button>
            )}
          </div>
        </div>
      )}
    </div>
  );
};
