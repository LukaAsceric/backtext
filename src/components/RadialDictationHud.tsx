import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  AlignLeft,
  Briefcase,
  Check,
  CheckCircle2,
  Code2,
  Feather,
  Globe,
  List,
  Loader2,
  Mail,
  MessageSquare,
  ScanEye,
  Sparkles,
  Wand2,
  X,
} from 'lucide-react';
import type { DictationPolishTemplate, VoiceTypingStatePayload } from '../types';
import { subscribeRadialPointer } from '../lib/ipc';
import { parseDictationError } from '../lib/dictationError';
import { parseVoiceEditStatus } from '../lib/voiceEditStatus';

/** Maximum number of user-configured polish templates rendered per Radial HUD ring page. */
export const MAX_RADIAL_SLICES = 6;
export const RADIAL_VIEWBOX_SIZE = 340;
export const RADIAL_CENTER = RADIAL_VIEWBOX_SIZE / 2;
/** Center Hub deadzone radius for hit testing (mirrors `src-tauri/src/lib.rs`). */
export const RADIAL_INNER_RADIUS = 52;
/** Inner arc radius — leaves a crisp translucent gap around the 92px Center Hub. */
export const RADIAL_ARC_INNER_RADIUS = 57;
/** Outer arc radius — leaves generous clearance inside 340×340 for +8px GPU hover lift & shadows. */
export const RADIAL_OUTER_RADIUS = 132;
export const RADIAL_COMPASS_RADIUS = 51;
export const RADIAL_CORNER_RADIUS = 12;
export const RADIAL_HUB_RADIUS = 46;
export const RADIAL_CONFIRM_CAP_Y_MAX = -18;
export const RADIAL_CANCEL_CAP_Y_MIN = 18;

/**
 * Returns `true` when pointer delta `(dx, dy)` relative to ring center hits the top
 * green confirmation cap (`Ok`, upper ~26 px inside the 92 px center hub).
 */
export function isRadialConfirmCapDelta(dx: number, dy: number): boolean {
  return Math.hypot(dx, dy) <= RADIAL_HUB_RADIUS && dy <= RADIAL_CONFIRM_CAP_Y_MAX;
}

/**
 * Returns `true` when pointer delta `(dx, dy)` relative to ring center hits the bottom
 * Split-Hub cancel cap ("Boden-Kalotte", lower ~26 px inside the 92 px center hub).
 */
export function isRadialCancelCapDelta(dx: number, dy: number): boolean {
  return Math.hypot(dx, dy) <= RADIAL_HUB_RADIUS && dy >= RADIAL_CANCEL_CAP_Y_MIN;
}

const WHEEL_STEP_THRESHOLD = 36;
const WHEEL_IDLE_RESET_MS = 220;
const WHEEL_COOLDOWN_PAGED_MS = 200;
const WHEEL_COOLDOWN_SELECT_MS = 140;
const POINTER_WAKE_DISTANCE_PX = 6;

export const DEFAULT_DICTATION_POLISH_TEMPLATES: readonly DictationPolishTemplate[] = [
  {
    id: 'clean',
    name: 'Klar',
    prompt:
      'Entferne Füllwörter (äh, ähm, halt), korrigiere Zeichensetzung und Groß-/Kleinschreibung, glätte den Satzbau leicht für klare, natürliche Formulierungen nahe am Gesprochenen und wende das Fachwörterbuch an.',
  },
  {
    id: 'professional',
    name: 'Professionell',
    prompt:
      'Formuliere das Diktat höflich, präzise und geschäftsmäßig mit sauberer Struktur, entferne Füllwörter und wende das Fachwörterbuch an. Ergänze keine Anrede oder Grußformel, sofern sie nicht diktiert wurden.',
  },
  {
    id: 'bullets',
    name: 'Stichpunkte',
    prompt:
      'Formatiere das Diktat als knappe, saubere Stichpunkte (- …), entferne Füllwörter, korrigiere Zeichensetzung und wende das Fachwörterbuch an.',
  },
  {
    id: 'english',
    name: 'Englisch',
    prompt:
      'Übersetze das Diktat in natürliches, idiomatisches Englisch, entferne Füllwörter, glätte den Satzbau leicht und wende Fachbegriffe aus dem Wörterbuch korrekt an. Gib den Text immer auf Englisch aus (überschreibe die Standard-Sprache).',
  },
];

export interface RadialSelectMeta {
  source?: 'pointer' | 'click' | 'wheel';
  page?: number;
}

/**
 * Computes the 0-based radial ring slice index for pointer offset `(dx, dy)` relative to the
 * ring center (`+x` right, `+y` down), returning `null` inside `innerRadius` (Center Hub).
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

/**
 * Slices `templates` into pages of at most `MAX_RADIAL_SLICES` (6) items.
 * Mirrors `radial_page_slice` in `src-tauri/src/controller/dictation.rs`.
 */
export function getRadialPageTemplates(
  templates: readonly DictationPolishTemplate[],
  page: number,
): {
  pageTemplates: readonly DictationPolishTemplate[];
  safePage: number;
  totalPages: number;
} {
  if (templates.length === 0) {
    return { pageTemplates: [], safePage: 0, totalPages: 1 };
  }
  const totalPages = Math.max(1, Math.ceil(templates.length / MAX_RADIAL_SLICES));
  const safePage = ((page % totalPages) + totalPages) % totalPages;
  const start = safePage * MAX_RADIAL_SLICES;
  return {
    pageTemplates: templates.slice(start, start + MAX_RADIAL_SLICES),
    safePage,
    totalPages,
  };
}

/**
 * Cycles the single-page scroll-wheel selection across `[null (Center/Raw), ...templates]`.
 * Positive `direction` steps clockwise; negative `direction` steps counter-clockwise.
 */
export function getNextWheelSelectionId(
  currentId: string | null,
  pageTemplates: readonly DictationPolishTemplate[],
  direction: 1 | -1,
): string | null {
  if (pageTemplates.length === 0) return null;
  const cycle: Array<string | null> = [null, ...pageTemplates.map((t) => t.id)];
  const currentIdx = cycle.indexOf(currentId);
  const safeIdx = currentIdx === -1 ? 0 : currentIdx;
  const nextIdx = (safeIdx + direction + cycle.length) % cycle.length;
  return cycle[nextIdx];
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

/**
 * Generates a C¹-smooth rounded annular sector path using quadratic Bezier corners through
 * the true geometric intersections, ensuring silky squircle corners at every slice count.
 */
export function describeRoundedArcPath(
  cx: number,
  cy: number,
  rInner: number,
  rOuter: number,
  startFromTopRad: number,
  endFromTopRad: number,
  cornerRadius: number = RADIAL_CORNER_RADIUS,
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

  const cr = Math.min(cornerRadius, (rOuter - rInner) * 0.42);
  const dOut = Math.min(cr / rOuter, sweep * 0.34);
  const dIn = Math.min(cr / rInner, sweep * 0.34);

  const oS = polarToCartesian(cx, cy, rOuter, startFromTopRad + dOut);
  const oE = polarToCartesian(cx, cy, rOuter, endFromTopRad - dOut);
  const cOE = polarToCartesian(cx, cy, rOuter, endFromTopRad);
  const rET = polarToCartesian(cx, cy, rOuter - cr, endFromTopRad);
  const rEB = polarToCartesian(cx, cy, rInner + cr, endFromTopRad);
  const cIE = polarToCartesian(cx, cy, rInner, endFromTopRad);
  const iE = polarToCartesian(cx, cy, rInner, endFromTopRad - dIn);
  const iS = polarToCartesian(cx, cy, rInner, startFromTopRad + dIn);
  const cIS = polarToCartesian(cx, cy, rInner, startFromTopRad);
  const rSB = polarToCartesian(cx, cy, rInner + cr, startFromTopRad);
  const rST = polarToCartesian(cx, cy, rOuter - cr, startFromTopRad);
  const cOS = polarToCartesian(cx, cy, rOuter, startFromTopRad);

  const largeOut = endFromTopRad - startFromTopRad - 2 * dOut > Math.PI ? 1 : 0;
  const largeIn = endFromTopRad - startFromTopRad - 2 * dIn > Math.PI ? 1 : 0;

  return [
    `M ${oS.x.toFixed(2)} ${oS.y.toFixed(2)}`,
    `A ${rOuter} ${rOuter} 0 ${largeOut} 1 ${oE.x.toFixed(2)} ${oE.y.toFixed(2)}`,
    `Q ${cOE.x.toFixed(2)} ${cOE.y.toFixed(2)} ${rET.x.toFixed(2)} ${rET.y.toFixed(2)}`,
    `L ${rEB.x.toFixed(2)} ${rEB.y.toFixed(2)}`,
    `Q ${cIE.x.toFixed(2)} ${cIE.y.toFixed(2)} ${iE.x.toFixed(2)} ${iE.y.toFixed(2)}`,
    `A ${rInner} ${rInner} 0 ${largeIn} 0 ${iS.x.toFixed(2)} ${iS.y.toFixed(2)}`,
    `Q ${cIS.x.toFixed(2)} ${cIS.y.toFixed(2)} ${rSB.x.toFixed(2)} ${rSB.y.toFixed(2)}`,
    `L ${rST.x.toFixed(2)} ${rST.y.toFixed(2)}`,
    `Q ${cOS.x.toFixed(2)} ${cOS.y.toFixed(2)} ${oS.x.toFixed(2)} ${oS.y.toFixed(2)}`,
    'Z',
  ].join(' ');
}

function describeArcStroke(
  cx: number,
  cy: number,
  radius: number,
  startFromTopRad: number,
  endFromTopRad: number,
): string {
  const s = polarToCartesian(cx, cy, radius, startFromTopRad);
  const e = polarToCartesian(cx, cy, radius, endFromTopRad);
  const large = endFromTopRad - startFromTopRad > Math.PI ? 1 : 0;
  return `M ${s.x.toFixed(2)} ${s.y.toFixed(2)} A ${radius} ${radius} 0 ${large} 1 ${e.x.toFixed(2)} ${e.y.toFixed(2)}`;
}

function truncateSliceLabel(name: string, maxChars: number): string {
  const trimmed = name.trim();
  if (trimmed.length <= maxChars) return trimmed;
  return `${trimmed.slice(0, Math.max(1, maxChars - 1))}…`;
}

type TemplateIconKind =
  | 'feather'
  | 'briefcase'
  | 'sparkle'
  | 'list'
  | 'mail'
  | 'chat'
  | 'globe'
  | 'code'
  | 'summary'
  | 'wand';

function pickTemplateIconKind(tpl: DictationPolishTemplate): TemplateIconKind {
  const hay = `${tpl.id} ${tpl.name} ${tpl.prompt}`.toLowerCase();
  if (tpl.id === 'minimal' || hay.includes('minimal') || hay.includes('rechtschreib')) {
    return 'feather';
  }
  if (
    tpl.id === 'professional' ||
    hay.includes('professionell') ||
    hay.includes('professional') ||
    hay.includes('geschäft') ||
    hay.includes('business') ||
    hay.includes('formal')
  ) {
    return 'briefcase';
  }
  if (
    tpl.id === 'bullets' ||
    hay.includes('stichpunkt') ||
    hay.includes('bullet') ||
    hay.includes('liste') ||
    hay.includes('todo') ||
    hay.includes('aufgabe')
  ) {
    return 'list';
  }
  if (hay.includes('mail') || hay.includes('brief') || hay.includes('betreff')) {
    return 'mail';
  }
  if (hay.includes('slack') || hay.includes('chat') || hay.includes('teams') || hay.includes('nachricht')) {
    return 'chat';
  }
  if (
    tpl.id === 'english' ||
    hay.includes('englisch') ||
    hay.includes('english') ||
    hay.includes('übersetz') ||
    hay.includes('translat') ||
    hay.includes('sprache')
  ) {
    return 'globe';
  }
  if (
    hay.includes('code') ||
    hay.includes('tech') ||
    hay.includes('commit') ||
    hay.includes('bug') ||
    hay.includes('dev')
  ) {
    return 'code';
  }
  if (hay.includes('zusammenfass') || hay.includes('summary') || hay.includes('tldr') || hay.includes('kurz')) {
    return 'summary';
  }
  if (tpl.id === 'clean' || hay.includes('klar') || hay.includes('glätt')) {
    return 'sparkle';
  }
  return 'wand';
}

function renderTemplateIcon(kind: TemplateIconKind, size: number, className?: string): React.ReactNode {
  switch (kind) {
    case 'feather':
      return <Feather size={size} className={className} aria-hidden="true" />;
    case 'briefcase':
      return <Briefcase size={size} className={className} aria-hidden="true" />;
    case 'list':
      return <List size={size} className={className} aria-hidden="true" />;
    case 'mail':
      return <Mail size={size} className={className} aria-hidden="true" />;
    case 'chat':
      return <MessageSquare size={size} className={className} aria-hidden="true" />;
    case 'globe':
      return <Globe size={size} className={className} aria-hidden="true" />;
    case 'code':
      return <Code2 size={size} className={className} aria-hidden="true" />;
    case 'summary':
      return <AlignLeft size={size} className={className} aria-hidden="true" />;
    case 'sparkle':
      return <Sparkles size={size} className={className} aria-hidden="true" />;
    default:
      return <Wand2 size={size} className={className} aria-hidden="true" />;
  }
}

export interface RadialDictationHudProps {
  state: VoiceTypingStatePayload;
  templates: readonly DictationPolishTemplate[];
  selectedTemplateId: string | null;
  triggerMode: 'toggle' | 'hold';
  /** Normalized live microphone RMS amplitude (`0..1`) streamed during active dictation. */
  audioLevel?: number;
  busyAction?: boolean;
  /** Optional counter incremented on each fresh dictation session to replay the entrance bloom. */
  sessionKey?: number;
  onSelectTemplate: (templateId: string | null, meta?: RadialSelectMeta) => void;
  onPageChange?: (page: number) => void;
  onInsert: () => void;
  onCancel: () => void;
}

type VisualPhase = 'entering' | 'active' | 'processing' | 'done' | 'cancelled' | 'error' | 'exiting';

/**
 * Tactile Frosted Ring Dictation HUD (`340 × 340`) spawned centered under the cursor.
 * - Center Hub (active): 3-band circle — top green `Ok` confirm cap, middle minimalist real-mic
 *   input visualizer + status label, bottom `Esc` cancel cap.
 * - Outer Ring: up to 6 C¹-rounded frosted arc capsules per page with GPU hover lift and a 60fps
 *   magnetic compass indicator hugging the center hub.
 * - Scroll wheel:
 *   - When `templates.length > 6`: flips cleanly between ring pages (with subtle page dots).
 *   - When `templates.length <= 6`: cycles selection directly across Center & templates.
 * - Entrance, Hover, Selection (ripple + confirmation), and Exit (retract + blur dissolve) animations.
 */
export const RadialDictationHud: React.FC<RadialDictationHudProps> = ({
  state,
  templates,
  selectedTemplateId,
  triggerMode,
  audioLevel = 0,
  busyAction = false,
  sessionKey = 0,
  onSelectTemplate,
  onPageChange,
  onInsert,
  onCancel,
}) => {
  const [hoveredId, setHoveredId] = useState<string | null>(null);
  const [isConfirmHovered, setIsConfirmHovered] = useState<boolean>(false);
  const [isCancelHovered, setIsCancelHovered] = useState<boolean>(false);
  const [currentPage, setCurrentPage] = useState<number>(0);
  const [pageBloomKey, setPageBloomKey] = useState<number>(0);
  const [visualPhase, setVisualPhase] = useState<VisualPhase>('active');
  const [pulseState, setPulseState] = useState<{
    key: number;
    tone: 'accent' | 'sage' | 'danger';
  } | null>(null);

  const shellRef = useRef<HTMLDivElement | null>(null);
  const svgRef = useRef<SVGSVGElement | null>(null);
  const compassPathRef = useRef<SVGPathElement | null>(null);

  // Continuous 60fps compass angle refs (avoids React re-renders during pointer sweeps)
  const compassCurrentRef = useRef<number>(0);
  const compassTargetRef = useRef<number | null>(null);
  const compassInitializedRef = useRef<boolean>(false);

  // Scroll-wheel accumulator & anti-jitter pointer refs
  const wheelAccumRef = useRef<number>(0);
  const wheelLastEventAtRef = useRef<number>(0);
  const wheelCooldownUntilRef = useRef<number>(0);
  const lastPointerDeltaRef = useRef<{ dx: number; dy: number } | null>(null);
  const wheelLockDeltaRef = useRef<{ dx: number; dy: number } | null>(null);

  const { pageTemplates, safePage, totalPages } = useMemo(
    () => getRadialPageTemplates(templates, currentPage),
    [templates, currentPage],
  );
  const isPaginated = totalPages > 1;

  // Keep currentPage clamped if templates shrink dynamically
  useEffect(() => {
    if (safePage !== currentPage) {
      setCurrentPage(safePage);
    }
  }, [safePage, currentPage]);

  const voiceEdit = parseVoiceEditStatus(state);
  const dictationError = parseDictationError(state);
  const isProcessing =
    voiceEdit?.phase === 'working' || (!state.active && state.status.includes('Transkribiert'));
  const isCancelled = !state.active && state.status === 'Abgebrochen';
  const isError =
    !state.active &&
    !isProcessing &&
    !isCancelled &&
    (voiceEdit?.phase === 'unchanged' || dictationError !== null);
  const isDone = !state.active && !isProcessing && !isCancelled && !isError;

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
    () => templates.find((t) => t.id === selectedTemplateId) ?? null,
    [templates, selectedTemplateId],
  );

  const hoveredTemplate = useMemo(
    () => pageTemplates.find((t) => t.id === hoveredId) ?? null,
    [pageTemplates, hoveredId],
  );

  const activeFocusTemplate = state.active
    ? hoveredTemplate ?? selectedTemplate
    : selectedTemplate;

  // Reset page & replay Entrance bloom on each fresh dictation session
  const prevActiveRef = useRef<boolean>(state.active);
  const prevSessionKeyRef = useRef<number>(sessionKey);
  useEffect(() => {
    const justStarted =
      (state.active && !prevActiveRef.current) ||
      (state.active && sessionKey !== prevSessionKeyRef.current);
    prevActiveRef.current = state.active;
    prevSessionKeyRef.current = sessionKey;

    if (justStarted) {
      setCurrentPage(0);
      setHoveredId(null);
      setIsConfirmHovered(false);
      setIsCancelHovered(false);
      setPulseState(null);
      wheelLockDeltaRef.current = null;
      lastPointerDeltaRef.current = null;
      wheelAccumRef.current = 0;
      compassInitializedRef.current = false;
      compassTargetRef.current = null;
      setVisualPhase('entering');
      const activeTimer = window.setTimeout(() => {
        setVisualPhase((curr) => (curr === 'entering' ? 'active' : curr));
      }, 280);
      return () => window.clearTimeout(activeTimer);
    }
    return undefined;
  }, [state.active, sessionKey]);

  // Orchestrate Selection ripple, Done confirmation, and graceful Exit dissolve before window hides
  useEffect(() => {
    if (state.active) {
      setVisualPhase((curr) => (curr === 'entering' ? curr : 'active'));
      return undefined;
    }
    setIsConfirmHovered(false);
    setIsCancelHovered(false);
    if (isProcessing) {
      setVisualPhase('processing');
      setPulseState((prev) => ({ key: (prev?.key ?? 0) + 1, tone: 'accent' }));
      return undefined;
    }
    if (isCancelled) {
      setVisualPhase('exiting');
      setPulseState((prev) => ({ key: (prev?.key ?? 0) + 1, tone: 'danger' }));
      return undefined;
    }
    if (isError) {
      setVisualPhase('error');
      const exitTimer = window.setTimeout(() => setVisualPhase('exiting'), 760);
      return () => window.clearTimeout(exitTimer);
    }
    // Completed ("Eingefügt" / "Fertig")
    setVisualPhase('done');
    setPulseState((prev) => ({ key: (prev?.key ?? 0) + 1, tone: 'sage' }));
    const exitTimer = window.setTimeout(() => setVisualPhase('exiting'), 760);
    return () => window.clearTimeout(exitTimer);
  }, [state.active, isProcessing, isCancelled, isError, isDone]);

  const sliceGeometry = useMemo(() => {
    const count = pageTemplates.length;
    if (count === 0) return [];
    const tau = Math.PI * 2;
    const step = tau / count;
    const pad = count > 1 ? (count >= 6 ? 0.042 : 0.048) : 0;
    const maxChars = count >= 6 ? 11 : count >= 5 ? 12 : 14;
    const centroidRadius = (RADIAL_ARC_INNER_RADIUS + RADIAL_OUTER_RADIUS) / 2;

    return pageTemplates.map((tpl, idx) => {
      const centerAngle = idx * step;
      const startAngle = centerAngle - step / 2 + pad;
      const endAngle = centerAngle + step / 2 - pad;
      const centroid = polarToCartesian(RADIAL_CENTER, RADIAL_CENTER, centroidRadius, centerAngle);
      const ux = Math.sin(centerAngle);
      const uy = -Math.cos(centerAngle);
      const d = describeRoundedArcPath(
        RADIAL_CENTER,
        RADIAL_CENTER,
        RADIAL_ARC_INNER_RADIUS,
        RADIAL_OUTER_RADIUS,
        startAngle,
        endAngle,
        RADIAL_CORNER_RADIUS,
      );
      return {
        tpl,
        idx,
        centerAngle,
        ux,
        uy,
        d,
        iconX: centroid.x - 7,
        iconY: centroid.y - 16,
        labelX: centroid.x,
        labelY: centroid.y + 9,
        iconKind: pickTemplateIconKind(tpl),
        shortName: truncateSliceLabel(tpl.name, maxChars),
      };
    });
  }, [pageTemplates]);

  // Keep magnetic compass target synced and animate on demand (0 idle rAF frames when settled or hidden)
  useEffect(() => {
    const pathEl = compassPathRef.current;
    if (!pathEl) return undefined;

    const showLoop = state.active || isProcessing;
    const targetId = state.active ? hoveredId ?? selectedTemplateId : selectedTemplateId;
    const found =
      showLoop && targetId ? sliceGeometry.find((s) => s.tpl.id === targetId) : undefined;

    if (!found) {
      compassTargetRef.current = null;
      pathEl.setAttribute('opacity', '0');
      return undefined;
    }

    const count = Math.max(1, pageTemplates.length);
    const step = (Math.PI * 2) / count;
    const halfSpan = Math.min(0.46, step * 0.36);

    const drawCompass = (angle: number) => {
      pathEl.setAttribute(
        'd',
        describeArcStroke(
          RADIAL_CENTER,
          RADIAL_CENTER,
          RADIAL_COMPASS_RADIUS,
          angle - halfSpan,
          angle + halfSpan,
        ),
      );
      pathEl.setAttribute('opacity', '1');
    };

    if (!compassInitializedRef.current) {
      compassCurrentRef.current = found.centerAngle;
      compassTargetRef.current = found.centerAngle;
      compassInitializedRef.current = true;
      drawCompass(found.centerAngle);
      return undefined;
    }

    compassTargetRef.current = found.centerAngle;
    const initialDiff = Math.atan2(
      Math.sin(found.centerAngle - compassCurrentRef.current),
      Math.cos(found.centerAngle - compassCurrentRef.current),
    );
    if (Math.abs(initialDiff) < 0.001) {
      compassCurrentRef.current = found.centerAngle;
      drawCompass(found.centerAngle);
      return undefined;
    }

    let rafId = 0;
    let lastTs = performance.now();

    const tick = (now: number) => {
      const dt = Math.min(0.05, Math.max(0.001, (now - lastTs) / 1000));
      lastTs = now;
      const target = compassTargetRef.current;
      if (target === null) {
        pathEl.setAttribute('opacity', '0');
        return;
      }
      const current = compassCurrentRef.current;
      const diff = Math.atan2(Math.sin(target - current), Math.cos(target - current));
      if (Math.abs(diff) < 0.001) {
        compassCurrentRef.current = target;
        drawCompass(target);
        return;
      }
      const next = current + diff * (1 - Math.exp(-18 * dt));
      compassCurrentRef.current = next;
      drawCompass(next);
      rafId = window.requestAnimationFrame(tick);
    };

    rafId = window.requestAnimationFrame(tick);
    return () => {
      if (rafId) window.cancelAnimationFrame(rafId);
    };
  }, [hoveredId, selectedTemplateId, state.active, isProcessing, sliceGeometry, pageTemplates.length]);

  const flipToPage = useCallback(
    (nextPageRaw: number) => {
      if (totalPages <= 1) return;
      const nextPage = ((nextPageRaw % totalPages) + totalPages) % totalPages;
      if (nextPage === safePage) return;
      setCurrentPage(nextPage);
      setPageBloomKey((k) => k + 1);
      onPageChange?.(nextPage);

      // Re-resolve slice under cursor on the newly displayed page
      const delta = lastPointerDeltaRef.current;
      const { pageTemplates: nextPageTpls } = getRadialPageTemplates(templates, nextPage);
      if (delta) {
        const sliceIdx = getRadialSliceIndex(delta.dx, delta.dy, RADIAL_INNER_RADIUS, nextPageTpls.length);
        const nextId = sliceIdx === null ? null : nextPageTpls[sliceIdx].id;
        setHoveredId(nextId);
        if (triggerMode === 'hold' && state.active) {
          onSelectTemplate(nextId, { source: 'pointer', page: nextPage });
        }
      } else {
        setHoveredId(null);
      }
    },
    [totalPages, safePage, onPageChange, templates, triggerMode, state.active, onSelectTemplate],
  );

  // Non-passive wheel handler: paginates when > 6 templates, or cycles selection directly when <= 6
  useEffect(() => {
    const el = shellRef.current;
    if (!el) return undefined;

    const handleWheel = (e: WheelEvent) => {
      if (!state.active || busyAction || templates.length === 0) return;
      e.preventDefault();
      e.stopPropagation();

      const rawDelta = Math.abs(e.deltaY) >= Math.abs(e.deltaX) ? e.deltaY : e.deltaX;
      if (Math.abs(rawDelta) < 1) return;

      const now = performance.now();
      if (now < wheelCooldownUntilRef.current) {
        return;
      }

      if (
        now - wheelLastEventAtRef.current > WHEEL_IDLE_RESET_MS ||
        (wheelAccumRef.current !== 0 && Math.sign(rawDelta) !== Math.sign(wheelAccumRef.current))
      ) {
        wheelAccumRef.current = 0;
      }
      wheelLastEventAtRef.current = now;
      wheelAccumRef.current += rawDelta;

      if (Math.abs(wheelAccumRef.current) < WHEEL_STEP_THRESHOLD) {
        return;
      }

      const direction: 1 | -1 = wheelAccumRef.current > 0 ? 1 : -1;
      wheelAccumRef.current = 0;

      if (isPaginated) {
        wheelCooldownUntilRef.current = now + WHEEL_COOLDOWN_PAGED_MS;
        flipToPage(safePage + direction);
      } else {
        wheelCooldownUntilRef.current = now + WHEEL_COOLDOWN_SELECT_MS;
        const nextId = getNextWheelSelectionId(selectedTemplateId, pageTemplates, direction);
        wheelLockDeltaRef.current = lastPointerDeltaRef.current ?? { dx: 0, dy: 0 };
        setHoveredId(nextId);
        onSelectTemplate(nextId, { source: 'wheel', page: 0 });
      }
    };

    el.addEventListener('wheel', handleWheel, { passive: false });
    return () => el.removeEventListener('wheel', handleWheel);
  }, [
    state.active,
    busyAction,
    templates.length,
    isPaginated,
    safePage,
    flipToPage,
    selectedTemplateId,
    pageTemplates,
    onSelectTemplate,
  ]);

  const lastNativePointerAtRef = useRef<number>(0);

  const applyPointerDelta = useCallback(
    (dx: number, dy: number) => {
      if (!state.active) return;

      // Ignore micro trackpad jitter immediately after a single-page wheel selection
      if (wheelLockDeltaRef.current) {
        const moved = Math.hypot(
          dx - wheelLockDeltaRef.current.dx,
          dy - wheelLockDeltaRef.current.dy,
        );
        if (moved < POINTER_WAKE_DISTANCE_PX) {
          return;
        }
        wheelLockDeltaRef.current = null;
      }

      lastPointerDeltaRef.current = { dx, dy };

      const overConfirm = isRadialConfirmCapDelta(dx, dy);
      const overCancel = isRadialCancelCapDelta(dx, dy);
      setIsConfirmHovered((prev) => (prev === overConfirm ? prev : overConfirm));
      setIsCancelHovered((prev) => (prev === overCancel ? prev : overCancel));
      if (overConfirm || overCancel) {
        setHoveredId((prev) => (prev === null ? prev : null));
        if (triggerMode === 'hold' && selectedTemplateId !== null) {
          onSelectTemplate(null, { source: 'pointer', page: safePage });
        }
        return;
      }

      if (pageTemplates.length === 0) return;

      const sliceIdx = getRadialSliceIndex(dx, dy, RADIAL_INNER_RADIUS, pageTemplates.length);
      const nextId = sliceIdx === null ? null : pageTemplates[sliceIdx].id;

      setHoveredId((prev) => (prev === nextId ? prev : nextId));
      if (triggerMode === 'hold' && nextId !== selectedTemplateId) {
        onSelectTemplate(nextId, { source: 'pointer', page: safePage });
      }
    },
    [state.active, pageTemplates, triggerMode, selectedTemplateId, safePage, onSelectTemplate],
  );

  // Subscribe to native 60fps global cursor deltas so hover highlighting works immediately on macOS
  // even while the non-activating Radial HUD stays in the background without stealing focus.
  useEffect(() => {
    if (!state.active) return undefined;
    return subscribeRadialPointer(({ dx, dy }) => {
      lastNativePointerAtRef.current = performance.now();
      applyPointerDelta(dx, dy);
    });
  }, [state.active, applyPointerDelta]);

  const handlePointerMove = (e: React.PointerEvent<SVGSVGElement>) => {
    if (!state.active) return;
    const svg = svgRef.current;
    if (!svg) return;
    const rect = svg.getBoundingClientRect();
    if (rect.width <= 0 || rect.height <= 0) return;

    const scaleX = RADIAL_VIEWBOX_SIZE / rect.width;
    const scaleY = RADIAL_VIEWBOX_SIZE / rect.height;
    const dx = (e.clientX - (rect.left + rect.width / 2)) * scaleX;
    const dy = (e.clientY - (rect.top + rect.height / 2)) * scaleY;
    applyPointerDelta(dx, dy);
  };

  const handleSliceClick = (tplId: string) => {
    if (!state.active || busyAction) return;
    wheelLockDeltaRef.current = null;
    if (triggerMode === 'toggle') {
      if (selectedTemplateId === tplId) {
        onInsert();
      } else {
        onSelectTemplate(tplId, { source: 'click', page: safePage });
      }
    } else {
      onSelectTemplate(tplId, { source: 'click', page: safePage });
    }
  };

  const handleCenterClick = () => {
    if (!state.active || busyAction) return;
    onInsert();
  };

  const centerPrimaryLabel = state.active
    ? activeFocusTemplate
      ? truncateSliceLabel(activeFocusTemplate.name, 14)
      : withScreenContext
        ? 'Kontext'
        : 'Rohtext'
    : voiceEdit
      ? voiceEdit.shortLabel
      : isProcessing
        ? withScreenContext
          ? 'Kontext…'
          : 'Verarbeite…'
        : isCancelled
          ? 'Abgebrochen'
          : isError
            ? dictationError?.shortLabel
            : state.status.toLowerCase().includes('eingefügt')
              ? 'Eingefügt'
              : 'Fertig';

  const centerSubLabel =
    !state.active && isDone && !voiceEdit && selectedTemplate
      ? truncateSliceLabel(selectedTemplate.name, 14)
      : null;

  const hasHoveredSlice = state.active && hoveredId !== null;
  const centerActiveHighlight = state.active && !activeFocusTemplate;
  const normalizedLevel = Math.max(0, Math.min(1, Number.isFinite(audioLevel) ? audioLevel : 0));
  // Subtle non-linear boost so normal conversational speech produces lively minimalist bars
  const shapedLevel = normalizedLevel > 0.01 ? Math.pow(Math.min(1, normalizedLevel * 1.45), 0.7) : 0;
  const micBarWeights = [0.44, 0.82, 1.0, 0.78, 0.4];

  return (
    <div
      ref={shellRef}
      id="hud-dictation-radial"
      data-phase={visualPhase}
      data-page={safePage}
      data-total-pages={totalPages}
      className={`dictation-radial-shell ${stateClass} phase-${visualPhase} ${withScreenContext ? 'has-context' : ''} ${hasHoveredSlice ? 'has-hover' : ''}`}
      role="radiogroup"
      aria-label="Diktat-Radialmenü"
    >
      {/* Expanding tactile confirmation ripple on selection / completion */}
      {pulseState && (
        <span
          key={pulseState.key}
          className={`dictation-radial-confirm-ring ${pulseState.tone}`}
          aria-hidden="true"
        />
      )}

      <svg
        ref={svgRef}
        className="dictation-radial-svg"
        viewBox={`0 0 ${RADIAL_VIEWBOX_SIZE} ${RADIAL_VIEWBOX_SIZE}`}
        width={RADIAL_VIEWBOX_SIZE}
        height={RADIAL_VIEWBOX_SIZE}
        onPointerMove={handlePointerMove}
        onPointerLeave={() => {
          const nativeStreamActive = performance.now() - lastNativePointerAtRef.current < 300;
          if (!nativeStreamActive) {
            lastPointerDeltaRef.current = null;
            if (!wheelLockDeltaRef.current) {
              setHoveredId(null);
            }
          }
        }}
      >
        {/* Outer rounded frosted arc capsules for up to 6 polish templates per page */}
        <g key={pageBloomKey} className={pageBloomKey > 0 ? 'dictation-radial-page-bloom' : undefined}>
          {sliceGeometry.map(({ tpl, idx, ux, uy, d, iconX, iconY, labelX, labelY, iconKind, shortName }) => {
            const isSelected = selectedTemplateId === tpl.id;
            const isHovered = state.active && hoveredId === tpl.id;
            const sliceStyle = {
              '--slice-ux': ux.toFixed(4),
              '--slice-uy': uy.toFixed(4),
              '--slice-stagger': `${idx * 22}ms`,
            } as React.CSSProperties;

            return (
              <g
                key={tpl.id}
                id={`hud-radial-slice-${tpl.id}`}
                data-template-id={tpl.id}
                role="radio"
                aria-checked={isSelected}
                aria-label={tpl.name}
                style={sliceStyle}
                className={`dictation-radial-slice ${isSelected ? 'selected' : ''} ${isHovered ? 'hovered' : ''} ${!state.active ? 'inactive' : ''}`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => handleSliceClick(tpl.id)}
              >
                <path d={d} className="dictation-radial-slice-path" />
                <g
                  className="dictation-radial-slice-icon"
                  transform={`translate(${iconX.toFixed(1)}, ${iconY.toFixed(1)})`}
                >
                  {renderTemplateIcon(iconKind, 14)}
                </g>
                <text
                  x={labelX.toFixed(1)}
                  y={labelY.toFixed(1)}
                  textAnchor="middle"
                  dominantBaseline="central"
                  className="dictation-radial-slice-label"
                >
                  {shortName}
                </text>
              </g>
            );
          })}
        </g>

        {/* Smooth 60fps magnetic compass indicator hugging the Center Hub */}
        <path
          ref={compassPathRef}
          id="hud-radial-compass"
          className="dictation-radial-compass"
          fill="none"
          opacity="0"
          aria-hidden="true"
        />
      </svg>

      {/* Center Hub: 3-Band active circle (Top green Ok / Middle real-mic visualizer / Bottom Esc) */}
      <div
        id="hud-radial-center"
        role="radio"
        aria-checked={selectedTemplateId === null}
        className={`dictation-radial-center ${stateClass} ${state.active ? 'is-split is-three-band' : ''} ${centerActiveHighlight ? 'is-center-active' : ''} ${selectedTemplateId === null ? 'is-raw' : 'is-polished'} ${isConfirmHovered ? 'is-confirm-hovered' : ''} ${isCancelHovered ? 'is-cancel-hovered' : ''}`}
      >
        {state.active ? (
          <>
            <button
              type="button"
              id="hud-radial-confirm-btn"
              className={`dictation-radial-center-confirm-cap ${isConfirmHovered ? 'is-hovered' : ''}`}
              onMouseDown={(e) => e.preventDefault()}
              onMouseEnter={() => {
                setIsCancelHovered(false);
                setIsConfirmHovered(true);
                if (!wheelLockDeltaRef.current) {
                  setHoveredId(null);
                  if (triggerMode === 'hold' && selectedTemplateId !== null) {
                    onSelectTemplate(null, { source: 'pointer', page: safePage });
                  }
                }
              }}
              onMouseLeave={() => setIsConfirmHovered(false)}
              onClick={handleCenterClick}
              disabled={busyAction}
              title={
                selectedTemplate
                  ? `${selectedTemplate.name} anwenden & einfügen (Enter)`
                  : 'Diktat bestätigen & einfügen (Enter)'
              }
              aria-label="Diktat bestätigen"
            >
              <Check size={10} strokeWidth={2.6} />
              <span>Ok</span>
            </button>

            <div
              id="hud-radial-mic-band"
              className="dictation-radial-center-middle"
              onMouseEnter={() => {
                setIsConfirmHovered(false);
                setIsCancelHovered(false);
                if (!wheelLockDeltaRef.current) {
                  setHoveredId(null);
                  if (triggerMode === 'hold' && selectedTemplateId !== null) {
                    onSelectTemplate(null, { source: 'pointer', page: safePage });
                  }
                }
              }}
            >
              <span
                id="hud-radial-mic-visualizer"
                data-audio-level={normalizedLevel.toFixed(2)}
                className={`dictation-radial-mic-bars ${withScreenContext ? 'is-context' : ''} ${shapedLevel === 0 ? 'is-idle' : 'is-live'}`}
                aria-hidden="true"
              >
                {micBarWeights.map((weight, idx) => {
                  const basePx = 3.5 + (idx === 2 ? 1.5 : idx === 1 || idx === 3 ? 0.8 : 0);
                  const heightPx = Math.min(18, basePx + shapedLevel * weight * 13.5);
                  return (
                    <span
                      key={idx}
                      className="dictation-radial-mic-bar"
                      style={{
                        height: `${heightPx.toFixed(1)}px`,
                        opacity: shapedLevel > 0 ? Math.min(1, 0.55 + shapedLevel * 0.45) : undefined,
                      }}
                    />
                  );
                })}
              </span>
              <span className="dictation-radial-center-label" id="hud-dictation-status">
                {centerPrimaryLabel}
              </span>
            </div>

            <button
              type="button"
              id="hud-radial-cancel-btn"
              className={`dictation-radial-center-cancel-cap ${isCancelHovered ? 'is-hovered' : ''}`}
              onMouseDown={(e) => e.preventDefault()}
              onMouseEnter={() => {
                setHoveredId(null);
                setIsConfirmHovered(false);
                setIsCancelHovered(true);
              }}
              onMouseLeave={() => setIsCancelHovered(false)}
              onClick={(e) => {
                e.stopPropagation();
                onCancel();
              }}
              disabled={busyAction}
              title="Diktat abbrechen (Esc)"
              aria-label="Diktat abbrechen"
            >
              <X size={10} />
              <span>Esc</span>
            </button>
          </>
        ) : (
          <div className="dictation-radial-center-top">
            <div className="dictation-radial-center-icon">
              {isProcessing ? (
                <Loader2 size={17} className="dictation-hud-spin" />
              ) : isCancelled ? (
                <X size={17} className="dictation-hud-icon-muted" />
              ) : isError ? (
                <AlertCircle size={17} className="dictation-hud-icon-error" />
              ) : (
                <CheckCircle2 size={17} className="dictation-hud-icon-done" />
              )}
            </div>

            <span className="dictation-radial-center-label" id="hud-dictation-status">
              {centerPrimaryLabel}
            </span>

            {centerSubLabel && <span className="dictation-radial-center-sub">{centerSubLabel}</span>}
          </div>
        )}
      </div>

      {/* Subtle screen-context badge at top of ring when 2nd trigger is active */}
      {withScreenContext && state.active && (
        <span
          id="hud-radial-context-badge"
          className="dictation-radial-context-pill"
          title="Screenerfassung aktiv (OCR + Vision)"
        >
          <ScanEye size={11} />
          Screen
        </span>
      )}

      {/* Bottom dock: unified frosted pager (only when > 6 templates) */}
      {state.active && isPaginated && (
        <div className="dictation-radial-bottom-dock">
          <div
            id="hud-radial-pager"
            className="dictation-radial-pager"
            title="Per Scrollrad zwischen Template-Seiten wechseln"
          >
            {Array.from({ length: totalPages }, (_, idx) => (
              <button
                key={idx}
                type="button"
                className={`dictation-radial-page-dot ${idx === safePage ? 'active' : ''}`}
                aria-label={`Seite ${idx + 1} von ${totalPages}`}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => flipToPage(idx)}
              />
            ))}
            <span className="dictation-radial-page-count">
              {safePage + 1}/{totalPages}
            </span>
          </div>
        </div>
      )}
    </div>
  );
};
