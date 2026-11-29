import React, { useState } from 'react';
import { Copy, Check, Shield, Terminal, Plus, Trash2, Activity } from 'lucide-react';
import type {
  Language,
  McpAuditEntry,
  McpClientConfigSnippets,
  McpGovernancePolicy,
  PrivacyRule,
} from '../types';

interface McpAndPrivacyViewProps {
  lang: Language;
  embedded?: boolean;
  policy: McpGovernancePolicy;
  snippets: McpClientConfigSnippets;
  auditLogs: McpAuditEntry[];
  privacyRules: PrivacyRule[];
  onSavePolicy: (policy: McpGovernancePolicy) => Promise<void>;
  onTogglePrivacyRule: (id: string, isEnabled: boolean) => Promise<void>;
  onAddPrivacyRule: (kind: string, pattern: string, description: string) => Promise<void>;
  onDeletePrivacyRule: (id: string) => Promise<void>;
}

export const McpAndPrivacyView: React.FC<McpAndPrivacyViewProps> = ({
  lang,
  embedded = false,
  policy,
  snippets,
  auditLogs,
  privacyRules,
  onSavePolicy,
  onTogglePrivacyRule,
  onAddPrivacyRule,
  onDeletePrivacyRule,
}) => {
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [ruleKind, setRuleKind] = useState('app_bundle');
  const [rulePattern, setRulePattern] = useState('');
  const [ruleDesc, setRuleDesc] = useState('');

  const copyText = (key: string, val: string) => {
    navigator.clipboard?.writeText(val).catch(() => {});
    setCopiedKey(key);
    setTimeout(() => setCopiedKey(null), 1600);
  };

  return (
    <div className={embedded ? 'settings-embedded-stack' : 'page-container'}>
      {!embedded && (
        <header className="page-header">
          <div>
            <h1 className="page-title">
              {lang === 'de' ? 'MCP & Datenschutz' : 'MCP & Privacy'}
            </h1>
          </div>
        </header>
      )}

      <div className="two-col-grid">
        {/* 1-Click MCP Client Configurations */}
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <Terminal size={15} />
              {lang === 'de' ? 'Agenten-Anbindung' : 'Agent Connection'}
            </span>
            <span className="pill pill-sage">stdio + HTTP :{policy.http_port}</span>
          </h2>

          <div>
            <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 5 }}>
              <strong style={{ fontSize: 12.5 }}>Claude Desktop (`claude_desktop_config.json`)</strong>
              <button
                type="button"
                className="mini-btn"
                onClick={() => copyText('claude', snippets.claude_desktop_json)}
              >
                {copiedKey === 'claude' ? <Check size={11} /> : <Copy size={11} />}{' '}
                {copiedKey === 'claude' ? 'Kopiert' : 'Kopieren'}
              </button>
            </div>
            <pre className="code-block">{snippets.claude_desktop_json}</pre>
          </div>

          <div>
            <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 5 }}>
              <strong style={{ fontSize: 12.5 }}>Cursor / Windsurf (`.cursor/mcp.json`)</strong>
              <button
                type="button"
                className="mini-btn"
                onClick={() => copyText('cursor', snippets.cursor_mcp_json)}
              >
                {copiedKey === 'cursor' ? <Check size={11} /> : <Copy size={11} />}{' '}
                {copiedKey === 'cursor' ? 'Kopiert' : 'Kopieren'}
              </button>
            </div>
            <pre className="code-block">{snippets.cursor_mcp_json}</pre>
          </div>

          <div>
            <div style={{ display: 'flex', justifyContent: 'space-between', marginBottom: 5 }}>
              <strong style={{ fontSize: 12.5 }}>Claude Code CLI</strong>
              <button
                type="button"
                className="mini-btn"
                onClick={() => copyText('cli', snippets.claude_code_cli)}
              >
                {copiedKey === 'cli' ? <Check size={11} /> : <Copy size={11} />}{' '}
                {copiedKey === 'cli' ? 'Kopiert' : 'Kopieren'}
              </button>
            </div>
            <pre className="code-block">{snippets.claude_code_cli}</pre>
          </div>
        </section>

        {/* Granular MCP Governance Switches */}
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 11 }}>
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <Shield size={15} />
              {lang === 'de' ? 'MCP-Zugriffsrichtlinien' : 'MCP Governance Policy'}
            </span>
          </h2>

          {(
            [
              ['enabled', 'MCP-Server aktivieren (stdio & localhost HTTP)'],
              ['allow_live_context', 'Live-Arbeitskontext freigeben (get_live_context)'],
              ['allow_raw_transcripts', 'Volltranskripte freigeben (get_meeting_transcript)'],
              ['allow_screenshare_ocr', 'Screen-Sharing-Folien & OCR freigeben (get_meeting_screenshots)'],
              ['allow_clipboard', 'Gefilterte Zwischenablage einbeziehen'],
              ['allow_agent_writeback', 'Agenten-Erkenntnisse zurückspeichern (remember_agent_insight)'],
            ] as const
          ).map(([field, label]) => (
            <label
              key={field}
              style={{
                display: 'flex',
                alignItems: 'center',
                justifyContent: 'space-between',
                padding: '9px 11px',
                borderRadius: 6,
                background: 'var(--bg-surface-subtle)',
                cursor: 'pointer',
              }}
            >
              <span style={{ fontSize: 13 }}>{label}</span>
              <input
                type="checkbox"
                checked={Boolean(policy[field])}
                onChange={(e) => onSavePolicy({ ...policy, [field]: e.target.checked })}
              />
            </label>
          ))}
        </section>
      </div>

      {/* Real-time MCP Audit Log (Live Tool Inspector removed per user preference) */}
      <section className="surface-sheet" id="mcp-audit-log-section">
        <div className="section-heading">
          <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
            <Activity size={15} />
            {lang === 'de' ? 'Echtzeit MCP-Audit-Log' : 'Real-Time MCP Audit Log'}
          </span>
          <span className="mono-ts">{auditLogs.length} Einträge</span>
        </div>

        {auditLogs.length === 0 ? (
          <div style={{ fontSize: 12.8, color: 'var(--text-secondary)' }}>
            {lang === 'de'
              ? 'Noch keine MCP-Tool-Aufrufe protokolliert. Sobald ein verbundener KI-Agent auf backtext zugreift, erscheint jeder Zugriff hier in Echtzeit.'
              : 'No MCP tool calls recorded yet. Connected AI agent requests will appear here in real time.'}
          </div>
        ) : (
          <table className="data-table">
            <thead>
              <tr>
                <th>Zeit</th>
                <th>Client</th>
                <th>Transport</th>
                <th>Tool</th>
                <th>Abfrage</th>
                <th>Latenz</th>
                <th>Status</th>
              </tr>
            </thead>
            <tbody>
              {auditLogs.slice(0, 15).map((log) => (
                <tr key={log.id}>
                  <td className="mono-ts">
                    {new Date(log.created_at).toLocaleTimeString([], {
                      hour: '2-digit',
                      minute: '2-digit',
                      second: '2-digit',
                    })}
                  </td>
                  <td>{log.client_name}</td>
                  <td className="mono-ts">{log.transport}</td>
                  <td className="mono-ts">{log.tool_name}</td>
                  <td>{log.query_summary}</td>
                  <td className="mono-ts">{log.duration_ms} ms</td>
                  <td>
                    <span className={`pill ${log.allowed ? 'pill-sage' : 'pill-terracotta'}`}>
                      {log.allowed ? 'Erlaubt' : 'Blockiert'}
                    </span>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        )}
      </section>

      {/* Privacy Blocklist Rules */}
      <section className="surface-sheet">
        <h2 className="section-heading">
          <span>
            {lang === 'de'
              ? 'Privacy Shield: Ausgeschlossene Apps, Domains & Fenster'
              : 'Privacy Shield: Excluded Apps, Domains & Windows'}
          </span>
        </h2>

        <div style={{ display: 'flex', flexDirection: 'column', gap: 8, marginBottom: 14 }}>
          {privacyRules.map((rule) => (
            <div
              key={rule.id}
              className="transcript-row"
              style={{ flexDirection: 'row', alignItems: 'center', justifyContent: 'space-between' }}
            >
              <div>
                <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
                  <span className="pill pill-neutral">{rule.kind}</span>
                  <code style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5 }}>{rule.pattern}</code>
                </div>
                <div style={{ fontSize: 12.5, color: 'var(--text-secondary)', marginTop: 3 }}>
                  {rule.description}
                </div>
              </div>
              <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
                <input
                  type="checkbox"
                  checked={rule.is_enabled}
                  onChange={(e) => onTogglePrivacyRule(rule.id, e.target.checked)}
                />
                {!rule.is_builtin && (
                  <button
                    type="button"
                    className="mini-btn"
                    onClick={() => onDeletePrivacyRule(rule.id)}
                  >
                    <Trash2 size={12} />
                  </button>
                )}
              </div>
            </div>
          ))}
        </div>

        <form
          onSubmit={async (e) => {
            e.preventDefault();
            if (!rulePattern.trim()) return;
            await onAddPrivacyRule(ruleKind, rulePattern, ruleDesc || 'Eigene Ausschlussregel');
            setRulePattern('');
            setRuleDesc('');
          }}
          style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}
        >
          <select
            className="select-field"
            style={{ width: 170 }}
            value={ruleKind}
            onChange={(e) => setRuleKind(e.target.value)}
          >
            <option value="app_bundle">App / Bundle-ID</option>
            <option value="domain_pattern">Domain / URL</option>
            <option value="window_title">Fenstertitel</option>
          </select>
          <input
            className="input-field"
            style={{ flex: 1, minWidth: 200 }}
            value={rulePattern}
            onChange={(e) => setRulePattern(e.target.value)}
            placeholder="z. B. com.apple.Terminal oder *internal-admin*"
          />
          <input
            className="input-field"
            style={{ flex: 1, minWidth: 200 }}
            value={ruleDesc}
            onChange={(e) => setRuleDesc(e.target.value)}
            placeholder="Beschreibung"
          />
          <button type="submit" className="btn">
            <Plus size={14} />
            Regel hinzufügen
          </button>
        </form>
      </section>
    </div>
  );
};
