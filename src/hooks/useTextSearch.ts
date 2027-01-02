import { useEffect, useMemo, useState } from 'react';
import type { TextSearchHit } from '../types';
import { callRpc } from '../lib/ipc';

const DEBOUNCE_MS = 140;
const MEETING_KINDS = ['meeting', 'transcript', 'screenshare'];
const NO_HITS: TextSearchHit[] = [];

interface TextSearchState {
  hits: TextSearchHit[];
  /** True until the hits belong to the current query. */
  pending: boolean;
  failed: boolean;
}

/** Debounced full-text search. Hits of an older query are never returned for a newer one. */
export function useTextSearch(
  query: string,
  sourceKinds?: string[],
  limit?: number,
): TextSearchState {
  const q = query.trim();
  const [result, setResult] = useState<{ q: string; hits: TextSearchHit[]; failed: boolean }>({
    q: '',
    hits: NO_HITS,
    failed: false,
  });
  useEffect(() => {
    if (q.length < 2) return;
    let stale = false;
    const timer = window.setTimeout(() => {
      callRpc('search_text', { query: q, sourceKinds, limit }).then(
        (hits) => !stale && setResult({ q, hits, failed: false }),
        () => !stale && setResult({ q, hits: NO_HITS, failed: true }),
      );
    }, DEBOUNCE_MS);
    return () => {
      stale = true;
      window.clearTimeout(timer);
    };
  }, [q, sourceKinds, limit]);

  if (q.length < 2) return { hits: NO_HITS, pending: false, failed: false };
  if (result.q !== q) return { hits: NO_HITS, pending: true, failed: false };
  return { hits: result.hits, pending: false, failed: result.failed };
}

/** Ids of meetings whose notes, transcript or shared screens contain the query. */
export function useMeetingTextMatches(query: string): Set<string> {
  const { hits } = useTextSearch(query, MEETING_KINDS, 500);
  return useMemo(() => new Set(hits.map((h) => String(h.metadata.meeting_id ?? ''))), [hits]);
}
