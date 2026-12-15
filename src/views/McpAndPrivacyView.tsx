import React, { useState } from 'react';
import { Copy, Check, Shield, Terminal, Activity, Cloud } from 'lucide-react';
import { CloudSyncSection } from '../components/CloudSyncSection';
import type {
  Language,
  McpAuditEntry,
  McpClientConfigSnippets,
  McpGovernancePolicy,
} from '../types';

interface McpAndPrivacyViewProps {
  lang: Language;
  embedded?: boolean;
  policy: McpGovernancePolicy;
  snippets: McpClientConfigSnippets;
  auditLogs: McpAuditEntry[];
  onSavePolicy: (policy: McpGovernancePolicy) => Promise<void>;
}

type McpSubTab = 'policy' | 'clients' | 'sync' | 'audit';

export const McpAndPrivacyView: React.FC<McpAndPrivacyViewProps> = ({
  lang,
  embedded = false,
  policy,
  snippets,
  auditLogs,
  onSavePolicy,
}) => {
  const [subTab, setSubTab] = useState<McpSubTab>('policy');
  const [copiedKey, setCopiedKey] = useState<string | null>(null);
  const [expandedLogId, setExpandedLogId] = useState<string | null>(null);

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
            <h1 className="page-title">MCP Server</h1>
          </div>
        </header>
      )}

      {/* Clean Zwischenebene sub-tabs matching Privacy Shield & Settings */}
      <div className="settings-subtab-bar" role="tablist">
        <button
          type="button"
          role="tab"
          id="mcp-subtab-policy"
          aria-selected={subTab === 'policy'}
          className={`settings-subtab-btn ${subTab === 'policy' ? 'active' : ''}`}
          onClick={() => setSubTab('policy')}
        >
          <Shield size={13} />
          {lang === 'de' ? 'Zugriffsrichtlinien' : 'Access Policy'}
          <span className={`pill ${policy.enabled ? 'pill-sage' : 'pill-neutral'}`}>
            {policy.enabled ? (lang === 'de' ? 'Aktiv' : 'On') : lang === 'de' ? 'Aus' : 'Off'}
          </span>
        </button>
        <button
          type="button"
          role="tab"
          id="mcp-subtab-clients"
          aria-selected={subTab === 'clients'}
          className={`settings-subtab-btn ${subTab === 'clients' ? 'active' : ''}`}
          onClick={() => setSubTab('clients')}
        >
          <Terminal size={13} />
          {lang === 'de' ? 'Client-Einrichtung' : 'Client Setup'}
          <span className="mono-ts">:{policy.http_port}</span>
        </button>
        <button
          type="button"
          role="tab"
          id="mcp-subtab-sync"
          aria-selected={subTab === 'sync'}
          className={`settings-subtab-btn ${subTab === 'sync' ? 'active' : ''}`}
          onClick={() => setSubTab('sync')}
        >
          <Cloud size={13} />
          {lang === 'de' ? 'Remote-Sync' : 'Remote Sync'}
        </button>
        <button
          type="button"
          role="tab"
          id="mcp-subtab-audit"
          aria-selected={subTab === 'audit'}
          className={`settings-subtab-btn ${subTab === 'audit' ? 'active' : ''}`}
          onClick={() => setSubTab('audit')}
        >
          <Activity size={13} />
          {lang === 'de' ? 'Audit-Log' : 'Audit Log'}
          <span className="mono-ts">{auditLogs.length}</span>
        </button>
      </div>

      {subTab === 'policy' && (
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 10 }}>
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <Shield size={15} />
              {lang === 'de' ? 'MCP-Zugriffsrichtlinien' : 'MCP Governance Policy'}
            </span>
            <span className="pill pill-sage">stdio + HTTP :{policy.http_port}</span>
          </h2>
          <p className="settings-section-hint">
            {lang === 'de'
              ? 'Bestimme feingranular, welche lokalen Daten verbundene KI-Agenten (Claude Desktop, Cursor, Claude Code) über MCP abrufen dürfen.'
              : 'Control exactly which local data connected AI agents (Claude Desktop, Cursor, Claude Code) may access via MCP.'}
          </p>

          {(
            [
              [
                'enabled',
                lang === 'de'
                  ? 'MCP-Server aktivieren (stdio & localhost HTTP)'
                  : 'Enable MCP Server (stdio & localhost HTTP)',
              ],
              [
                'allow_live_context',
                lang === 'de'
                  ? 'Live-Arbeitskontext freigeben (get_live_context)'
                  : 'Expose live desktop context (get_live_context)',
              ],
              [
                'allow_raw_transcripts',
                lang === 'de'
                  ? 'Volltranskripte freigeben (get_meeting_transcript)'
                  : 'Expose full transcripts (get_meeting_transcript)',
              ],
              [
                'allow_screenshare_ocr',
                lang === 'de'
                  ? 'Screen-Captures & OCR freigeben (get_meeting_screenshots)'
                  : 'Expose screen captures & OCR (get_meeting_screenshots)',
              ],
              [
                'allow_clipboard',
                lang === 'de'
                  ? 'Gefilterte Zwischenablage einbeziehen'
                  : 'Include filtered clipboard context',
              ],
              [
                'allow_agent_writeback',
                lang === 'de'
                  ? 'Agenten-Erkenntnisse zurückspeichern (remember_agent_insight)'
                  : 'Allow agent insight writeback (remember_agent_insight)',
              ],
            ] as const
          ).map(([field, label]) => (
            <label
              key={field}
              className="settings-toggle-row"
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
      )}

      {subTab === 'clients' && (
        <section className="surface-sheet" style={{ display: 'flex', flexDirection: 'column', gap: 14 }}>
          <h2 className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <Terminal size={15} />
              {lang === 'de' ? 'Agenten-Anbindung (1-Klick-Snippets)' : 'Agent Connection Snippets'}
            </span>
            <span className="pill pill-sage">stdio + HTTP :{policy.http_port}</span>
          </h2>

          <div>
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 5 }}>
              <strong style={{ fontSize: 12.5 }}>Claude Desktop (<code>claude_desktop_config.json</code>)</strong>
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
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 5 }}>
              <strong style={{ fontSize: 12.5 }}>Cursor / Windsurf (<code>.cursor/mcp.json</code>)</strong>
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
            <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 5 }}>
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

          {snippets.codex_cli_toml && (
            <div>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 5 }}>
                <strong style={{ fontSize: 12.5 }}>ChatGPT / Codex CLI (<code>~/.codex/config.toml</code>)</strong>
                <button
                  type="button"
                  className="mini-btn"
                  onClick={() => copyText('codex', snippets.codex_cli_toml ?? '')}
                >
                  {copiedKey === 'codex' ? <Check size={11} /> : <Copy size={11} />}{' '}
                  {copiedKey === 'codex' ? 'Kopiert' : 'Kopieren'}
                </button>
              </div>
              <pre className="code-block">{snippets.codex_cli_toml}</pre>
            </div>
          )}

          {snippets.antigravity_cli_json && (
            <div>
              <div style={{ display: 'flex', justifyContent: 'space-between', alignItems: 'center', marginBottom: 5 }}>
                <strong style={{ fontSize: 12.5 }}>Antigravity IDE & CLI (<code>~/.gemini/antigravity/mcp_config.json</code>)</strong>
                <button
                  type="button"
                  className="mini-btn"
                  onClick={() => copyText('antigravity', snippets.antigravity_cli_json ?? '')}
                >
                  {copiedKey === 'antigravity' ? <Check size={11} /> : <Copy size={11} />}{' '}
                  {copiedKey === 'antigravity' ? 'Kopiert' : 'Kopieren'}
                </button>
              </div>
              <pre className="code-block">{snippets.antigravity_cli_json}</pre>
            </div>
          )}
        </section>
      )}

      {subTab === 'sync' && <CloudSyncSection lang={lang} />}

      {subTab === 'audit' && (
        <section className="surface-sheet mcp-audit-sheet" id="mcp-audit-log-section">
          <div className="section-heading">
            <span style={{ display: 'inline-flex', alignItems: 'center', gap: 7 }}>
              <Activity size={15} />
              {lang === 'de' ? 'Echtzeit MCP-Audit-Log' : 'Real-Time MCP Audit Log'}
            </span>
            <span className="mono-ts">
              {auditLogs.length}{' '}
              {lang === 'de'
                ? auditLogs.length === 1
                  ? 'Eintrag'
                  : 'Einträge'
                : auditLogs.length === 1
                  ? 'entry'
                  : 'entries'}
            </span>
          </div>

          {auditLogs.length === 0 ? (
            <div style={{ fontSize: 12.8, color: 'var(--text-secondary)' }}>
              {lang === 'de'
                ? 'Noch keine MCP-Tool-Aufrufe protokolliert. Sobald ein verbundener KI-Agent auf backtext zugreift, erscheint jeder Zugriff hier in Echtzeit.'
                : 'No MCP tool calls recorded yet. Connected AI agent requests will appear here in real time.'}
            </div>
          ) : (
            <div className="mcp-audit-list" role="list">
              {auditLogs.map((log) => {
                const isExpanded = expandedLogId === log.id;
                const dt = new Date(log.created_at);
                const now = new Date();
                const isSameDay =
                  dt.getFullYear() === now.getFullYear() &&
                  dt.getMonth() === now.getMonth() &&
                  dt.getDate() === now.getDate();
                const shortTime = isSameDay
                  ? dt.toLocaleTimeString([], {
                      hour: '2-digit',
                      minute: '2-digit',
                      second: '2-digit',
                    })
                  : `${dt.toLocaleDateString([], { day: '2-digit', month: '2-digit' })} ${dt.toLocaleTimeString([], {
                      hour: '2-digit',
                      minute: '2-digit',
                    })}`;
                return (
                  <div
                    key={log.id}
                    role="listitem"
                    className={`mcp-audit-row ${isExpanded ? 'is-expanded' : ''}`}
                    onClick={() =>
                      setExpandedLogId((prev) => (prev === log.id ? null : log.id))
                    }
                    title={
                      log.query_summary
                        ? lang === 'de'
                          ? 'Klicken zum Auf-/Zuklappen der vollständigen Abfrage'
                          : 'Click to expand/collapse full query'
                        : undefined
                    }
                  >
                    <div className="mcp-audit-row-top">
                      <div className="mcp-audit-row-left">
                        <span
                          className={`mcp-audit-dot ${log.allowed ? 'is-allowed' : 'is-blocked'}`}
                          aria-hidden="true"
                        />
                        <code className="mcp-audit-tool">{log.tool_name}</code>
                        <span
                          className="mcp-audit-client"
                          title={`${log.client_name} (${log.transport})`}
                        >
                          {log.client_name}
                          <span className="mcp-audit-transport">{log.transport}</span>
                        </span>
                      </div>
                      <div className="mcp-audit-row-right">
                        <span className="mcp-audit-latency">{log.duration_ms} ms</span>
                        <span className="mcp-audit-time" title={dt.toLocaleString()}>
                          {shortTime}
                        </span>
                        <span
                          className={`pill ${log.allowed ? 'pill-sage' : 'pill-terracotta'}`}
                          style={{ padding: '2px 8px', fontSize: 10.8 }}
                        >
                          {log.allowed
                            ? lang === 'de'
                              ? 'Erlaubt'
                              : 'Allowed'
                            : lang === 'de'
                              ? 'Blockiert'
                              : 'Blocked'}
                        </span>
                      </div>
                    </div>

                    {log.query_summary && (
                      <div className="mcp-audit-query">
                        <code>{log.query_summary}</code>
                      </div>
                    )}
                  </div>
                );
              })}
            </div>
          )}
        </section>
      )}
    </div>
  );
};
