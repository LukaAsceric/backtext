import { useCallback, useEffect, useRef, useState } from 'react';
import type { MediaImportState } from '../types';
import { callRpc, pickMediaFile, subscribeMainWindowShown } from '../lib/ipc';

export function isImportRunning(state: MediaImportState | null): boolean {
  return (
    state?.stage === 'converting' ||
    state?.stage === 'transcribing' ||
    state?.stage === 'summarizing'
  );
}

/** State and actions of the audio/video file import; progress events arrive via `setState`. */
export function useMediaImport(
  enabled: boolean,
  refreshBootstrap: (preferredMeetingId?: string) => Promise<void>,
) {
  const [state, setState] = useState<MediaImportState | null>(null);
  const stateRef = useRef(state);
  stateRef.current = state;

  // Restore the progress line after a reload, and catch up after the window was hidden
  useEffect(() => {
    if (!enabled) return;
    const load = () => {
      callRpc('get_media_import').then(setState, () => {});
    };
    load();
    return subscribeMainWindowShown(() => {
      if (isImportRunning(stateRef.current)) void refreshBootstrap();
      load();
    });
  }, [enabled, refreshBootstrap]);

  const onImport = useCallback(async () => {
    let fileName = '';
    try {
      const path = await pickMediaFile();
      if (!path) return;
      fileName = path.split('/').pop() ?? path;
      setState(null);
      const { meeting_id } = await callRpc('start_media_import', { path });
      // A progress event can arrive before the command returns; it wins
      setState((prev) =>
        prev?.meeting_id === meeting_id
          ? prev
          : { meeting_id, file_name: fileName, stage: 'converting', progress_pct: 0, error: null },
      );
      await refreshBootstrap(meeting_id);
    } catch (err) {
      // Cancelling during the conversion also rejects the command; that is no error
      setState((prev) =>
        prev?.stage === 'cancelled'
          ? prev
          : {
              meeting_id: '',
              file_name: fileName,
              stage: 'error',
              progress_pct: 0,
              error: err instanceof Error ? err.message : String(err),
            },
      );
    }
  }, [refreshBootstrap]);

  const onCancel = useCallback(() => {
    // Fails only if the import has already finished
    callRpc('cancel_media_import').catch(() => {});
  }, []);

  const onDismiss = useCallback(() => setState(null), []);

  return { state, setState, onImport, onCancel, onDismiss };
}

export type MediaImportControls = Omit<ReturnType<typeof useMediaImport>, 'setState'> & {
  recording: boolean;
};
