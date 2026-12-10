import React, { useMemo, useRef, useState } from 'react';
import { AlertCircle, CheckCircle2, Loader2, ScanEye, Sparkles, X } from 'lucide-react';
import type { DictationPolishTemplate, VoiceTypingStatePayload } from '../types';

export const MAX_RADIAL_SLICES = 8;
export const RADIAL_VIEWBOX_SIZE = 310;
export const RADIAL_CENTER = RADIAL_VIEWBOX_SIZE / 2;
export const RADIAL_INNER_RADIUS = 48;
export const RADIAL_OUTER_RADIUS = 120;
export const RADIAL_OUTER_RADIUS_ACTIVE = 128;

export const DEFAULT_DICTATION_POLISH_TEMPLATES: readonly DictationPolishTemplate[] = [
  {
    id: 'minimal',
    name: 'Minimal',
    prompt:
      'Korrigiere ausschließlich Zeichensetzung, Groß-/Kleinschreibung, entferne Füllwörter (äh, ähm, halt) und wende Fachbegriffe aus dem Wörterbuch an. Verändere niemals die Wortwahl oder Bedeutung.',
  },
  {
    id: 'clean',
    name: 'Klar',
    prompt:
      'Glätte Satzbau leicht für klare, professionelle Formulierungen, entferne Füllwörter (äh, ähm, halt), korrigiere Zeichensetzung und wende das Fachwörterbuch an.',
  },
  {
    id: 'bullets',
    name: 'Stichpunkte',
    prompt:
      'Formatiere das Diktat als knappe, saubere Stichpunkte (- …), entferne Füllwörter und wende das Fachwörterbuch an.',
  },
];

/**
 * Computes the 0-based radial ring slice index for pointer offset `(dx, dy)` relative to the
 * donut center (`+x` right, `+y` down), returning `null` inside `innerRadius` (Center Hub).
 * Slice `0` is centered at 12 o'clock (top) and subsequent slices proceed clockwise.
 * Mirrors `radial_slice_index_for_delta` in `src-tauri/src/controller/dictation.rs`.
 */
export function getRadialSliceIndex(
  dx: number,
  dy: number,
  innerRadius: number,
  sliceCount: number,
): number | null {
  if (sliceCount <= 0 || Math.hypot(dx, dy) <= innerRadius) {
    return null;
  }
  const tau = Math.PI * 2;
  const step = tau / sliceCount;
  const angleFromTop = Math.atan2(dx, -dy);
  const shifted = (((angleFromTop + step / 2) % tau) + tau) % tau;
  return Math.floor(shifted / step) % sliceCount;
}

function polarToCartesian(
  cx: number,
  cy: number,
  radius: number,
  angleFromTopRad: number,
): { x: number; y: number } {
  return {
    x: cx + radius * Math.sin(angleFromTopRad),
    y: cy - radius * Math.cos(angleFromTopRad),
  };
}

function describeDonutSlicePath(
  cx: number,
  cy: number,
  rInner: number,
  rOuter: number,
  startFromTopRad: number,
  endFromTopRad: number,
): string {
  const sweep = endFromTopRad - startFromTopRad;
  if (sweep >= Math.PI * 1.999) {
    // Full 360-degree annulus for single-template rings using two 180-degree arcs
    return [
      `M ${cx} ${cy - rOuter}`,
      `A ${rOuter} ${rOuter} 0 1 1 ${cx} ${cy + rOuter}`,
      `A ${rOuter} ${rOuter} 0 1 1 ${cx} ${cy - rOuter}`,
      `M ${cx} ${cy - rInner}`,
      `A ${rInner} ${rInner} 0 1 0 ${cx} ${cy + rInner}`,
      `A ${rInner} ${rInner} 0 1 0 ${cx} ${cy - rInner}`,
      'Z',
    ].join(' ');
  }

  const p1 = polarToCartesian(cx, cy, rOuter, startFromTopRad);
  const p2 = polarToCartesian(cx, cy, rOuter, endFromTopRad);
  const p3 = polarToCartesian(cx, cy, rInner, endFromTopRad);
  const p4 = polarToCartesian(cx, cy, rInner, startFromTopRad);
  const largeArc = sweep > Math.PI ? 1 : 0;

  return [
    `M ${p1.x.toFixed(2)} ${p1.y.toFixed(2)}`,
    `A ${rOuter} ${rOuter} 0 ${largeArc} 1 ${p2.x.toFixed(2)} ${p2.y.toFixed(2)}`,
    `L ${p3.x.toFixed(2)} ${p3.y.toFixed(2)}`,
    `A ${rInner} ${rInner} 0 ${largeArc} 0 ${p4.x.toFixed(2)} ${p4.y.toFixed(2)}`,
    'Z',
  ].join(' ');
}

function truncateSliceLabel(name: string, maxChars: number): string {
  const trimmed = name.trim();
  if (trimmed.length <= maxChars) return trimmed;
  return `${trimmed.slice(0, Math.max(1, maxChars - 1))}…`;
}

export interface RadialDictationHudProps {
  state: VoiceTypingStatePayload;
  templates: readonly DictationPolishTemplate[];
  selectedTemplateId: string | null;
  triggerMode: 'toggle' | 'hold';
  busyAction?: boolean;
  onSelectTemplate: (templateId: string | null) => void;
  onInsert: () => void;
  onCancel: () => void;
}

/**
 * Circular Donut / Pie-Menu Dictation HUD spawned centered under the cursor.
 * - Center Hub (default): pure transcription (`selectedTemplateId === null`) or screen-context mode.
 * - Ring Slices: all user-configured polish templates (up to 8 visible slices).
 * - Hold mode: hovering a slice immediately selects it so releasing the trigger key applies it.
 * - Toggle mode: clicking a slice selects it; clicking Center or the already-selected slice finishes & inserts.
 */
export const RadialDictationHud: React.FC<RadialDictationHudProps> = ({
  state,
  templates,
  selectedTemplateId,
  triggerMode,
  busyAction = false,
  onSelectTemplate,
  onInsert,
  onCancel,
}) => {
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const visibleTemplates = useMemo(() => templates.slice(0, MAX_RADIAL_SLICES), [templates]);

  const isProcessing = !state.active && state.status.includes('Transkribiert');
  const isCancelled = !state.active && state.status === 'Abgebrochen';
  const isError =
    !state.active &&
    !isProcessing &&
    !isCancelled &&
    (state.status.startsWith('STT-Fehler') ||
      state.status.includes('Keine Sprache') ||
      state.status.includes('Fehler'));

  const stateClass = state.active
    ? 'recording'
    : isProcessing
      ? 'processing'
      : isCancelled
        ? 'cancelled'
        : isError
          ? 'error'
          : 'done';

  const withScreenContext = Boolean(state.with_screen_context);

  const selectedTemplate = useMemo(
    () => visibleTemplates.find((t) => t.id === selectedTemplateId) ?? null,
    [visibleTemplates, selectedTemplateId],
  );

  const sliceGeometry = useMemo(() => {
    const count = visibleTemplates.length;
    if (count === 0) return [];
    const tau = Math.PI * 2;
    const step = tau / count;
    const pad = count > 1 ? 0.036 : 0;
    const labelRadius = count >= 6 ? 86 : 84;
    const maxChars = count >= 7 ? 10 : count >= 5 ? 12 : 14;

    return visibleTemplates.map((tpl, idx) => {
      const centerAngle = idx * step;
      const startAngle = centerAngle - step / 2 + pad;
      const endAngle = centerAngle + step / 2 - pad;
      const labelPos = polarToCartesian(RADIAL_CENTER, RADIAL_CENTER, labelRadius, centerAngle);
      return {
        tpl,
        startAngle,
        endAngle,
        labelPos,
        shortName: truncateSliceLabel(tpl.name, maxChars),
      };
    });
  }, [visibleTemplates]);

  const handlePointerMove = (e: React.PointerEvent<SVGSVGElement>) => {
    if (!state.active || visibleTemplates.length === 0) return;
    const svg = svgRef.current;
    if (!svg) return;
    const rect = svg.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;

    const scaleX = RADIAL_VIEWBOX_SIZE / rect.width;
    const scaleY = RADIAL_VIEWBOX_SIZE / rect.height;
    const dx = (e.clientX - (rect.left + rect.width / 2)) * scaleX;
    const dy = (e.clientY - (rect.top + rect.height / 2)) * scaleY;
    const sliceIdx = getRadialSliceIndex(dx, dy, RADIAL_INNER_RADIUS, visibleTemplates.length);
    const nextId = sliceIdx === null ? null : visibleTemplates[sliceIdx].id;

    if (nextId !== hoveredId) {
      setHoveredId(nextId);
    }
    if (triggerMode === 'hold' && nextId !== selectedTemplateId) {
      onSelectTemplate(nextId);
    }
  };

  const handleSliceClick = (tplId: string) => {
    if (!state.active || busyAction) return;
    if (triggerMode === 'toggle') {
      if (selectedTemplateId === tplId) {
        onInsert();
      } else {
        onSelectTemplate(tplId);
      }
    } else {
      onSelectTemplate(tplId);
    }
  };

  const handleCenterClick = () => {
    if (!state.active || busyAction) return;
    onInsert();
  };

  const centerPrimaryLabel = state.active
    ? selectedTemplate
      ? truncateSliceLabel(selectedTemplate.name, 12)
      : withScreenContext
        ? 'Kontext'
        : 'Transkribieren'
    : isProcessing
      ? withScreenContext
        ? 'Kontext…'
        : 'Verarbeite…'
      : isCancelled
        ? 'Abgebrochen'
        : isError
          ? 'Fehler'
          : state.status.toLowerCase().includes('eingefügt')
            ? 'Eingefügt'
            : 'Fertig';

  const centerSubLabel = state.active
    ? selectedTemplate
      ? triggerMode === 'hold'
        ? 'Loslassen'
        : 'Einfügen ↵'
      : triggerMode === 'hold'
        ? withScreenContext
          ? 'Screen aktiv'
          : 'Rohtext'
        : 'Einfügen ↵'
    : null;

  return (
    <div
      id="hud-dictation-radial"
      className={`dictation-radial-shell ${stateClass} ${withScreenContext ? 'has-context' : ''}`}
      role="radiogroup"
      aria-label="Diktat-Radialmenü"
    >
      <svg
        ref={svgRef}
        className="dictation-radial-svg"
        viewBox={`0 0 ${RADIAL_VIEWBOX_SIZE} ${RADIAL_VIEWBOX_SIZE}`}
        width={RADIAL_VIEWBOX_SIZE}
        height={RADIAL_VIEWBOX_SIZE}
        onPointerMove={handlePointerMove}
        onPointerLeave={() => setHoveredId(null)}
      >
        {/* Outer donut slices for user-configured polish templates */}
        {sliceGeometry.map(({ tpl, startAngle, endAngle, labelPos, shortName }) => {
          const isSelected = selectedTemplateId === tpl.id;
          const isHovered = hoveredId === tpl.id;
          const rOuter =
            isSelected || (state.active && isHovered)
              ? RADIAL_OUTER_RADIUS_ACTIVE
              : RADIAL_OUTER_RADIUS;
          const d = describeDonutSlicePath(
            RADIAL_CENTER,
            RADIAL_CENTER,
            RADIAL_INNER_RADIUS,
            rOuter,
            startAngle,
            endAngle,
          );
          return (
            <g
              key={tpl.id}
              id={`hud-radial-slice-${tpl.id}`}
              data-template-id={tpl.id}
              role="radio"
              aria-checked={isSelected}
              aria-label={tpl.name}
              className={`dictation-radial-slice ${isSelected ? 'selected' : ''} ${isHovered ? 'hovered' : ''} ${!state.active ? 'inactive' : ''}`}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => handleSliceClick(tpl.id)}
            >
              <path d={d} className="dictation-radial-slice-path" />
              <text
                x={labelPos.x}
                y={labelPos.y}
                textAnchor="middle"
                dominantBaseline="central"
                className="dictation-radial-slice-label"
              >
                {shortName}
              </text>
            </g>
          );
        })}
      </svg>

      {/* Center Hub: Default "Nur Transkribieren" (or Screen-Context indicator) */}
      <button
        type="button"
        id="hud-radial-center"
        role="radio"
        aria-checked={selectedTemplateId === null}
        className={`dictation-radial-center ${stateClass} ${selectedTemplateId === null ? 'is-raw' : 'is-polished'}`}
        onMouseDown={(e) => e.preventDefault()}
        onMouseEnter={() => {
          setHoveredId(null);
          if (state.active && triggerMode === 'hold' && selectedTemplateId !== null) {
            onSelectTemplate(null);
          }
        }}
        onClick={handleCenterClick}
        disabled={busyAction || !state.active}
        title={
          selectedTemplate
            ? `${selectedTemplate.name} anwenden & einfügen`
            : 'Nur transkribieren & einfügen'
        }
      >
        <div className="dictation-radial-center-icon">
          {state.active ? (
            selectedTemplate ? (
              <Sparkles size={14} className="dictation-radial-sparkle" />
            ) : withScreenContext ? (
              <ScanEye size={14} className="dictation-radial-context-icon" />
            ) : (
              <span className="dictation-hud-wave" aria-hidden="true">
                <span className="dictation-hud-wave-bar" />
                <span className="dictation-hud-wave-bar" />
                <span className="dictation-hud-wave-bar" />
                <span className="dictation-hud-wave-bar" />
              </span>
            )
          ) : isProcessing ? (
            <Loader2 size={16} className="dictation-hud-spin" />
          ) : isCancelled ? (
            <X size={16} className="dictation-hud-icon-muted" />
          ) : isError ? (
            <AlertCircle size={16} className="dictation-hud-icon-error" />
          ) : (
            <CheckCircle2 size={16} className="dictation-hud-icon-done" />
          )}
        </div>

        <span className="dictation-radial-center-label" id="hud-dictation-status">
          {centerPrimaryLabel}
        </span>

        {centerSubLabel && <span className="dictation-radial-center-sub">{centerSubLabel}</span>}
      </button>

      {/* Subtle screen-context badge at top-right of hub when 2nd trigger is active */}
      {withScreenContext && state.active && (
        <span
          id="hud-radial-context-badge"
          className="dictation-radial-context-pill"
          title="Screenerfassung aktiv (OCR + Vision)"
        >
          <ScanEye size={10} />
          Screen
        </span>
      )}

      {/* Subtle discard pill at bottom when actively dictating in Toggle mode */}
      {state.active && triggerMode === 'toggle' && (
        <button
          type="button"
          id="hud-radial-cancel-btn"
          className="dictation-radial-cancel-btn"
          onMouseDown={(e) => e.preventDefault()}
          onClick={onCancel}
          disabled={busyAction}
          title="Diktat abbrechen (Esc)"
          aria-label="Diktat abbrechen"
        >
          <X size={11} />
        </button>
      )}
    </div>
  );
};
