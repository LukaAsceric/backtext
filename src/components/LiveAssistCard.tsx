import React, { useEffect, useState } from 'react';
import { MessageCircleQuestion } from 'lucide-react';
import type { AiProviderSettings, Language, LiveAssistSettings } from '../types';
import { callRpc, setLiveAssistShortcut, stopNativeShortcutRecording } from '../lib/ipc';
import { formatKeyCombo } from '../lib/liveAssist';
import { LLM_PROVIDER_DEFAULT_MODELS } from '../lib/llmProviders';
import { ApiProviderOptions } from './ApiProviderOptions';
import { ShortcutTriggerPicker } from './ShortcutTriggerPicker';

type Slot = 'answer' | 'cheat_sheet';
const errorText = (err: unknown) => (err instanceof Error ? err.message : String(err));

/** Settings of the live answer help: two shortcuts, screen share protection and model. */
export const LiveAssistCard: React.FC<{ lang: Language; aiSettings: AiProviderSettings }> = ({
  lang,
  aiSettings,
}) => {
  const de = lang === 'de';
  const [settings, setSettings] = useState<LiveAssistSettings | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<
    Partial<Record<Slot, { ok: boolean; msg: string } | null>>
  >({});

  useEffect(() => {
    let gone = false;
    callRpc('get_live_assist_settings').then(
      (loaded) => !gone && setSettings(loaded),
      (err) => !gone && setError(errorText(err)),
    );
    return () => {
      gone = true;
    };
  }, []);

  const save = async (patch: Partial<LiveAssistSettings>) => {
    if (!settings) return;
    const next = { ...settings, ...patch };
    setSettings(next);
    setError(null);
    try {
      await callRpc('save_live_assist_settings', { settings: next });
    } catch (err) {
      setSettings(settings);
      setError(errorText(err));
    }
  };

  const applyShortcut = async (slot: Slot, spec: string) => {
    setFeedback((f) => ({ ...f, [slot]: null }));
    try {
      await setLiveAssistShortcut(slot, spec);
      const field = slot === 'answer' ? 'shortcut' : 'cheat_sheet_shortcut';
      setSettings((s) => s && { ...s, [field]: spec });
      const msg = spec
        ? `${de ? 'Aktiv' : 'Active'}: ${formatKeyCombo(spec, lang)}`
        : de
          ? 'Kürzel entfernt'
          : 'Shortcut removed';
      setFeedback((f) => ({ ...f, [slot]: { ok: true, msg } }));
    } catch (err) {
      void stopNativeShortcutRecording();
      setFeedback((f) => ({ ...f, [slot]: { ok: false, msg: errorText(err) } }));
    }
  };

  const shortcutRow = (slot: Slot, rowId: string, label: string, hint: string) => {
    const value = (slot === 'answer' ? settings?.shortcut : settings?.cheat_sheet_shortcut) ?? '';
    return (
      <div className="live-assist-row" id={rowId}>
        <span className="data-row-text">
          <strong>{label}</strong>
          {hint}
        </span>
        <ShortcutTriggerPicker
          id={`${rowId}-picker`}
          lang={lang}
          value={value}
          displayLabel={value ? formatKeyCombo(value, lang) : de ? 'Kein Kürzel' : 'No shortcut'}
          feedback={feedback[slot]}
          presets={[]}
          onApply={(spec) => applyShortcut(slot, spec)}
        />
        {value && (
          <button type="button" className="mini-btn" onClick={() => void applyShortcut(slot, '')}>
            {de ? 'Kürzel entfernen' : 'Remove shortcut'}
          </button>
        )}
      </div>
    );
  };

  return (
    <section className="surface-sheet settings-card" id="live-assist-card">
      <h2 className="section-heading">
        <span className="data-card-title">
          <MessageCircleQuestion size={15} />
          {de ? 'Antworthilfe im Termin' : 'Live answer help'}
        </span>
      </h2>
      {shortcutRow(
        'answer',
        'live-assist-shortcut-row',
        de ? 'Antwort anzeigen' : 'Show an answer',
        de
          ? 'Drücken, sobald die Frage gestellt ist. Esc schliesst die Karte. Läuft nur während einer Aufnahme.'
          : 'Press once the question was asked. Esc closes the card. Works only while recording.',
      )}
      {shortcutRow(
        'cheat_sheet',
        'cheat-sheet-shortcut-row',
        de ? 'Spickzettel ein- und ausblenden' : 'Show or hide the cheat sheet',
        de
          ? 'Zeigt deine geprüften Antworten und hebt die passende hervor.'
          : 'Shows your checked answers and highlights the matching one.',
      )}
      {settings && (
        <>
          <label className="settings-toggle-row">
            <span className="data-row-text">
              <strong>
                {de ? 'Bei Bildschirmfreigabe ausblenden' : 'Hide while sharing the screen'}
              </strong>
              {de
                ? 'Blendet beide aus, auch wenn backtext die Freigabe nicht sicher erkennt. Kurz nach Beginn einer Freigabe können sie noch rund zwei Sekunden sichtbar sein.'
                : 'Hides both, also when backtext cannot tell for sure. They may stay visible for about two seconds after you start sharing.'}
            </span>
            <input
              id="live-assist-hide-toggle"
              type="checkbox"
              checked={settings.hide_while_sharing}
              onChange={(e) => void save({ hide_while_sharing: e.target.checked })}
            />
          </label>
          <div className="settings-field-grid">
            <label className="settings-field-label">
              <span>{de ? 'KI-Anbieter für Antworten' : 'AI provider for answers'}</span>
              <select
                id="live-assist-provider-select"
                className="select-field"
                value={settings.llm_provider}
                onChange={(e) => void save({ llm_provider: e.target.value, llm_model: '' })}
              >
                <option value="">{de ? 'Wie im Chat' : 'Same as chat'}</option>
                <ApiProviderOptions
                  lang={lang}
                  aiSettings={aiSettings}
                  selected={settings.llm_provider}
                  onlyConnected
                />
                <optgroup label={de ? 'Weitere' : 'More'}>
                  {(aiSettings.custom_llm_endpoints ?? []).map((ep) => (
                    <option key={ep.id} value={`custom:${ep.id}`}>
                      {ep.name}
                    </option>
                  ))}
                  <option value="local_ollama">{de ? 'Lokal via Ollama' : 'Local via Ollama'}</option>
                </optgroup>
              </select>
            </label>
            {settings.llm_provider && (
              <label className="settings-field-label">
                <span>{de ? 'Modell' : 'Model'}</span>
                <input
                  id="live-assist-model-input"
                  className="input-field"
                  placeholder={LLM_PROVIDER_DEFAULT_MODELS[settings.llm_provider] ?? ''}
                  value={settings.llm_model}
                  onChange={(e) => setSettings({ ...settings, llm_model: e.target.value })}
                  onBlur={() => void save({})}
                />
              </label>
            )}
          </div>
          <p className="settings-section-hint">
            {de
              ? 'Gesprächsausschnitt und Notizen früherer Termine mit derselben Firma gehen an diesen Anbieter. Hole vorher das Einverständnis ein, zum Beispiel: „Ich nutze ein KI-Werkzeug, das mitschreibt und mir beim Antworten hilft. Ist das für alle in Ordnung?“'
              : 'The last part of the conversation and notes from earlier meetings with the same company go to this provider. Ask for consent first, for example: “I use an AI tool that takes notes and helps me answer. Is that fine with everyone?”'}
          </p>
        </>
      )}
      {error && (
        <p className="data-card-error" role="alert">
          {error}
        </p>
      )}
    </section>
  );
};
