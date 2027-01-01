import React, { useState } from 'react';
import { CheckCircle2, Globe, KeyRound, Pencil, Plus, Trash2 } from 'lucide-react';
import type { CustomLlmEndpoint, Language, ProviderTestResult } from '../types';

export interface CustomLlmEndpointDraft {
  id?: string;
  name: string;
  baseUrl: string;
  apiFormat: string;
  defaultModel?: string;
  apiKey?: string;
  clearApiKey?: boolean;
}

interface CustomLlmEndpointsSectionProps {
  lang: Language;
  endpoints: CustomLlmEndpoint[];
  activeProvider: string;
  activeModel: string;
  testingProvider: string | null;
  testResults: Record<string, ProviderTestResult>;
  onTestProvider: (provider: string) => Promise<ProviderTestResult>;
  onActivateEndpoint: (ep: CustomLlmEndpoint) => Promise<void>;
  onUpsertEndpoint: (draft: CustomLlmEndpointDraft) => Promise<void>;
  onDeleteEndpoint: (id: string) => Promise<void>;
}

const PRESETS: Array<{
  label: string;
  name: string;
  baseUrl: string;
  apiFormat: string;
  defaultModel: string;
}> = [
  {
    label: 'LM Studio',
    name: 'LM Studio',
    baseUrl: 'http://127.0.0.1:1234/v1',
    apiFormat: 'openai_chat_completions',
    defaultModel: '',
  },
  {
    label: 'Strata / Gateway',
    name: 'Strata',
    baseUrl: 'https://api.strata.example/v1',
    apiFormat: 'openai_chat_completions',
    defaultModel: '',
  },
  {
    label: 'Azure OpenAI',
    name: 'Azure OpenAI',
    baseUrl: 'https://RESSOURCENNAME.openai.azure.com/openai/v1',
    apiFormat: 'openai_chat_completions',
    defaultModel: '',
  },
  {
    label: 'Amazon Bedrock',
    name: 'Amazon Bedrock',
    baseUrl: 'https://bedrock-runtime.us-east-1.amazonaws.com/openai/v1',
    apiFormat: 'openai_chat_completions',
    defaultModel: 'openai.gpt-oss-120b-1:0',
  },
  {
    label: 'Responses API',
    name: 'OpenAI Responses',
    baseUrl: 'https://api.openai.com/v1',
    apiFormat: 'openai_responses',
    defaultModel: 'gpt-6-luna',
  },
  {
    label: 'Messages API',
    name: 'Anthropic Messages',
    baseUrl: 'https://api.anthropic.com/v1',
    apiFormat: 'anthropic_messages',
    defaultModel: 'claude-sonnet-5-6',
  },
];

function formatProtocolBadge(apiFormat: string): string {
  switch (apiFormat) {
    case 'openai_responses':
      return 'Responses API';
    case 'anthropic_messages':
      return 'Messages API';
    default:
      return 'Chat Completions';
  }
}

export const CustomLlmEndpointsSection: React.FC<CustomLlmEndpointsSectionProps> = ({
  lang,
  endpoints,
  activeProvider,
  testingProvider,
  testResults,
  onTestProvider,
  onActivateEndpoint,
  onUpsertEndpoint,
  onDeleteEndpoint,
}) => {
  const [showForm, setShowForm] = useState(false);
  const [editingId, setEditingId] = useState<string | undefined>(undefined);
  const [editingHasKey, setEditingHasKey] = useState(false);
  const [name, setName] = useState('');
  const [baseUrl, setBaseUrl] = useState('');
  const [apiFormat, setApiFormat] = useState<string>('openai_chat_completions');
  const [defaultModel, setDefaultModel] = useState('');
  const [apiKey, setApiKey] = useState('');
  const [clearApiKey, setClearApiKey] = useState(false);
  const [saving, setSaving] = useState(false);
  const [errorMsg, setErrorMsg] = useState<string | null>(null);
  const [testingId, setTestingId] = useState<string | null>(null);

  const openNewForm = (preset?: (typeof PRESETS)[number]) => {
    setEditingId(undefined);
    setEditingHasKey(false);
    setName(preset?.name ?? '');
    setBaseUrl(preset?.baseUrl ?? '');
    setApiFormat(preset?.apiFormat ?? 'openai_chat_completions');
    setDefaultModel(preset?.defaultModel ?? '');
    setApiKey('');
    setClearApiKey(false);
    setErrorMsg(null);
    setShowForm(true);
  };

  const openEditForm = (ep: CustomLlmEndpoint) => {
    setEditingId(ep.id);
    setEditingHasKey(ep.api_key_set);
    setName(ep.name);
    setBaseUrl(ep.base_url);
    setApiFormat(ep.api_format);
    setDefaultModel(ep.default_model);
    setApiKey('');
    setClearApiKey(false);
    setErrorMsg(null);
    setShowForm(true);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !baseUrl.trim()) return;
    setSaving(true);
    setErrorMsg(null);
    try {
      await onUpsertEndpoint({
        id: editingId,
        name: name.trim(),
        baseUrl: baseUrl.trim(),
        apiFormat,
        defaultModel: defaultModel.trim(),
        apiKey: apiKey.trim() || undefined,
        clearApiKey: clearApiKey && !apiKey.trim(),
      });
      setShowForm(false);
    } catch (err) {
      setErrorMsg(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section className="surface-sheet settings-card" id="custom-llm-endpoints-card">
      <h2 className="section-heading">
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
          <Globe size={15} />
          {lang === 'de'
            ? 'Eigene LLM-Endpunkte (LM Studio, Strata, Gateways)'
            : 'Custom LLM Endpoints (LM Studio, Strata, Gateways)'}
        </span>
        <button
          type="button"
          id="add-custom-llm-btn"
          className="mini-btn"
          style={{ display: 'inline-flex', alignItems: 'center', gap: 4 }}
          onClick={() => openNewForm()}
        >
          <Plus size={12} />
          {lang === 'de' ? 'Endpunkt hinzufügen' : 'Add Endpoint'}
        </button>
      </h2>

      <p className="settings-section-hint">
        {lang === 'de'
          ? 'Verbinde beliebige lokale oder Enterprise-Gateways via Chat Completions (/chat/completions), OpenAI Responses (/responses) oder Anthropic Messages (/messages).'
          : 'Connect local servers or custom AI gateways via Chat Completions (/chat/completions), OpenAI Responses (/responses), or Anthropic Messages (/messages).'}
      </p>

      <div style={{ display: 'flex', gap: 6, flexWrap: 'wrap', alignItems: 'center' }}>
        <span className="mono-ts">{lang === 'de' ? 'Vorlagen:' : 'Presets:'}</span>
        {PRESETS.map((p) => (
          <button
            key={p.label}
            type="button"
            className="mini-btn"
            onClick={() => openNewForm(p)}
          >
            + {p.label}
          </button>
        ))}
      </div>

      {showForm && (
        <form
          onSubmit={handleSubmit}
          className="transcript-row"
          style={{ gap: 10, padding: 12, marginTop: 4 }}
        >
          <div style={{ display: 'grid', gridTemplateColumns: '1fr 1fr', gap: 8 }}>
            <label className="settings-field-label">
              <span>{lang === 'de' ? 'Name' : 'Name'}</span>
              <input
                id="custom-endpoint-name-input"
                className="input-field"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="z. B. LM Studio oder Strata"
                required
              />
            </label>
            <label className="settings-field-label">
              <span>{lang === 'de' ? 'API-Protokoll' : 'API Protocol'}</span>
              <select
                id="custom-endpoint-format-select"
                className="select-field"
                value={apiFormat}
                onChange={(e) => setApiFormat(e.target.value)}
              >
                <option value="openai_chat_completions">
                  OpenAI Chat Completions (/chat/completions)
                </option>
                <option value="openai_responses">OpenAI Responses API (/responses)</option>
                <option value="anthropic_messages">Anthropic Messages API (/messages)</option>
              </select>
            </label>
          </div>

          <div style={{ display: 'grid', gridTemplateColumns: '1.3fr 1fr', gap: 8 }}>
            <label className="settings-field-label">
              <span>Base-URL</span>
              <input
                id="custom-endpoint-url-input"
                className="input-field"
                style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                value={baseUrl}
                onChange={(e) => setBaseUrl(e.target.value)}
                placeholder="http://127.0.0.1:1234/v1"
                required
              />
            </label>
            <label className="settings-field-label">
              <span>{lang === 'de' ? 'Standard-Modell' : 'Default Model'}</span>
              <input
                id="custom-endpoint-model-input"
                className="input-field"
                style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                value={defaultModel}
                onChange={(e) => setDefaultModel(e.target.value)}
                placeholder="z. B. qwen2.5-coder-14b"
              />
            </label>
          </div>

          <label className="settings-field-label">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
              <KeyRound size={12} />
              {lang === 'de'
                ? editingHasKey
                  ? 'API-Key (leer lassen, um aktuellen Key zu behalten)'
                  : 'API-Key (optional — für lokale Server leer lassen)'
                : editingHasKey
                  ? 'API Key (leave empty to keep existing key)'
                  : 'API Key (optional — leave blank for local servers)'}
            </span>
            <input
              id="custom-endpoint-key-input"
              type="password"
              className="input-field"
              value={apiKey}
              onChange={(e) => {
                setApiKey(e.target.value);
                if (e.target.value.trim()) setClearApiKey(false);
              }}
              placeholder={editingHasKey ? '••••••••' : 'sk-... (optional)'}
            />
          </label>

          {editingHasKey && !apiKey.trim() && (
            <label style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12 }}>
              <input
                type="checkbox"
                checked={clearApiKey}
                onChange={(e) => setClearApiKey(e.target.checked)}
              />
              <span>
                {lang === 'de' ? 'Gespeicherten API-Key entfernen' : 'Remove stored API key'}
              </span>
            </label>
          )}

          {errorMsg && (
            <div className="pill pill-terracotta" style={{ fontSize: 12 }}>
              {errorMsg}
            </div>
          )}

          <div style={{ display: 'flex', justifyContent: 'flex-end', gap: 8 }}>
            <button
              type="button"
              className="mini-btn"
              onClick={() => {
                setShowForm(false);
                setErrorMsg(null);
              }}
            >
              {lang === 'de' ? 'Abbrechen' : 'Cancel'}
            </button>
            <button
              type="submit"
              id="custom-endpoint-save-btn"
              className="btn btn-primary"
              disabled={saving || !name.trim() || !baseUrl.trim()}
            >
              {saving
                ? lang === 'de'
                  ? 'Speichere…'
                  : 'Saving…'
                : lang === 'de'
                  ? 'Speichern'
                  : 'Save'}
            </button>
          </div>
        </form>
      )}

      {endpoints.length === 0 ? (
        <div className="transcript-row" style={{ fontSize: 12.3, color: 'var(--text-tertiary)' }}>
          {lang === 'de'
            ? 'Noch kein eigener Endpunkt eingerichtet. Klicke auf „+ LM Studio“ oder „Endpunkt hinzufügen“.'
            : 'No custom endpoints configured yet. Click “+ LM Studio” or “Add Endpoint”.'}
        </div>
      ) : (
        <div style={{ display: 'flex', flexDirection: 'column', gap: 7 }}>
          {endpoints.map((ep) => {
            const providerId = `custom:${ep.id}`;
            const isActive = activeProvider === providerId;
            const testRes = testResults[providerId];
            const isTesting = testingProvider === providerId || testingId === ep.id;
            return (
              <div key={ep.id} className="transcript-row" style={{ gap: 6 }}>
                <div className="transcript-meta">
                  <div style={{ display: 'flex', alignItems: 'center', gap: 7, flexWrap: 'wrap', minWidth: 0 }}>
                    <strong style={{ fontSize: 12.8 }}>{ep.name}</strong>
                    <span className="pill pill-neutral">{formatProtocolBadge(ep.api_format)}</span>
                    <span className={`pill ${ep.api_key_set ? 'pill-sage' : 'pill-neutral'}`}>
                      {ep.api_key_set
                        ? lang === 'de'
                          ? 'Key gesetzt'
                          : 'Key set'
                        : lang === 'de'
                          ? 'Ohne Key'
                          : 'No Key'}
                    </span>
                  </div>
                  <div style={{ display: 'flex', gap: 5, alignItems: 'center', flexShrink: 0 }}>
                    <button
                      type="button"
                      className="mini-btn"
                      disabled={isTesting}
                      onClick={async () => {
                        setTestingId(ep.id);
                        try {
                          await onTestProvider(providerId);
                        } finally {
                          setTestingId(null);
                        }
                      }}
                    >
                      {isTesting ? (lang === 'de' ? 'Prüfe…' : 'Testing…') : 'Test'}
                    </button>
                    <button
                      type="button"
                      id={`activate-custom-endpoint-${ep.id}`}
                      className={`mini-btn ${isActive ? 'active-choice' : ''}`}
                      onClick={() => void onActivateEndpoint(ep)}
                    >
                      {isActive && <CheckCircle2 size={11} />}
                      {isActive
                        ? lang === 'de'
                          ? 'Aktiv'
                          : 'Active'
                        : lang === 'de'
                          ? 'Als LLM nutzen'
                          : 'Use as LLM'}
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      title={lang === 'de' ? 'Bearbeiten' : 'Edit'}
                      onClick={() => openEditForm(ep)}
                    >
                      <Pencil size={11} />
                    </button>
                    <button
                      type="button"
                      className="mini-btn"
                      title={lang === 'de' ? 'Löschen' : 'Delete'}
                      onClick={() => void onDeleteEndpoint(ep.id)}
                    >
                      <Trash2 size={11} />
                    </button>
                  </div>
                </div>
                <div className="mono-ts" style={{ wordBreak: 'break-all' }}>
                  {ep.base_url}
                  {ep.default_model ? ` · Modell: ${ep.default_model}` : ''}
                </div>
                {testRes && (
                  <div
                    className="mono-ts"
                    style={{
                      color: testRes.ok ? 'var(--accent-sage)' : 'var(--accent-terracotta)',
                    }}
                  >
                    {testRes.ok ? '✓ ' : '✗ '}
                    {testRes.message}
                  </div>
                )}
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
};
