import React, { useMemo, useState } from 'react';
import {
  Search,
  Plus,
  Trash2,
  Globe,
  Lock,
  Compass,
  MessageCircle,
  Mail,
  Terminal,
  Code2,
  Folder,
  Calendar,
  FileText,
  AppWindow,
  Shield,
  Video,
  Layers,
  X,
  type LucideIcon,
} from 'lucide-react';
import type { Language, PrivacyAppEntry, PrivacyRule, PrivacyShieldState } from '../types';

interface PrivacyShieldViewProps {
  lang: Language;
  state: PrivacyShieldState;
  onUpdateSettings: (patch: {
    captureMode?: 'all_except_excluded' | 'only_included';
    scrubSecretsEnabled?: boolean;
  }) => Promise<void>;
  onToggleApp: (name: string, bundleId: string, included: boolean) => Promise<void>;
  onToggleWebsite: (domain: string, included: boolean) => Promise<void>;
  onAddApp: (name: string, bundleId: string, included: boolean) => Promise<void>;
  onAddWebsite: (domain: string, included: boolean) => Promise<void>;
  onRemoveCustomItem: (
    kind: 'app' | 'website',
    ruleId: string | null,
    identifier: string,
  ) => Promise<void>;
  onToggleWindowRule: (id: string, isEnabled: boolean) => Promise<void>;
  onAddWindowRule: (pattern: string, description: string) => Promise<void>;
  onDeleteWindowRule: (id: string) => Promise<void>;
}

type SubTab = 'apps' | 'websites' | 'windows';
type StatusFilter = 'all' | 'included' | 'excluded';

const AppTileIcon: React.FC<{ app: PrivacyAppEntry }> = ({ app }) => {
  const key = `${app.name} ${app.bundle_id}`.toLowerCase();

  let bg = 'linear-gradient(135deg, #4b5563, #374151)';
  let Icon: LucideIcon = AppWindow;

  if (key.includes('1password') || key.includes('bitwarden') || key.includes('keychain') || key.includes('schlüsselbund')) {
    bg = 'linear-gradient(135deg, #1d4ed8, #2563eb)';
    Icon = Lock;
  } else if (key.includes('safari')) {
    bg = 'linear-gradient(135deg, #0ea5e9, #2563eb)';
    Icon = Compass;
  } else if (key.includes('chrome') || key.includes('arc') || key.includes('firefox') || key.includes('brave') || key.includes('edge')) {
    bg = 'linear-gradient(135deg, #2563eb, #0284c7)';
    Icon = Globe;
  } else if (key.includes('whatsapp')) {
    bg = 'linear-gradient(135deg, #22c55e, #16a34a)';
    Icon = MessageCircle;
  } else if (key.includes('nachrichten') || key.includes('messages') || key.includes('mobilesms')) {
    bg = 'linear-gradient(135deg, #34d399, #10b981)';
    Icon = MessageCircle;
  } else if (key.includes('slack')) {
    bg = 'linear-gradient(135deg, #7c3aed, #6d28d9)';
    Icon = MessageCircle;
  } else if (key.includes('teams') || key.includes('zoom')) {
    bg = 'linear-gradient(135deg, #3b82f6, #1d4ed8)';
    Icon = Video;
  } else if (key.includes('finder')) {
    bg = 'linear-gradient(135deg, #38bdf8, #2563eb)';
    Icon = Folder;
  } else if (key.includes('mail')) {
    bg = 'linear-gradient(135deg, #3b82f6, #0ea5e9)';
    Icon = Mail;
  } else if (key.includes('terminal') || key.includes('iterm') || key.includes('warp') || key.includes('ghostty')) {
    bg = 'linear-gradient(135deg, #27272a, #09090b)';
    Icon = Terminal;
  } else if (key.includes('cursor') || key.includes('vscode') || key.includes('code') || key.includes('xcode') || key.includes('zed')) {
    bg = 'linear-gradient(135deg, #1e293b, #334155)';
    Icon = Code2;
  } else if (key.includes('kalender') || key.includes('ical') || key.includes('calendar')) {
    bg = 'linear-gradient(135deg, #ef4444, #dc2626)';
    Icon = Calendar;
  } else if (key.includes('notizen') || key.includes('notes') || key.includes('notion')) {
    bg = 'linear-gradient(135deg, #f59e0b, #d97706)';
    Icon = FileText;
  } else if (key.includes('figma') || key.includes('linear')) {
    bg = 'linear-gradient(135deg, #6366f1, #4f46e5)';
    Icon = Layers;
  }

  return (
    <span className="privacy-app-icon" style={{ background: bg }} aria-hidden="true">
      <Icon size={15} />
    </span>
  );
};

const PillSwitch: React.FC<{
  id?: string;
  checked: boolean;
  disabled?: boolean;
  label: string;
  onChange: (next: boolean) => void;
}> = ({ id, checked, disabled, label, onChange }) => (
  <button
    type="button"
    id={id}
    role="switch"
    aria-checked={checked}
    aria-label={label}
    disabled={disabled}
    className={`privacy-switch ${checked ? 'is-on' : ''}`}
    onClick={() => onChange(!checked)}
  >
    <span className="privacy-switch-thumb" />
  </button>
);

export const PrivacyShieldView: React.FC<PrivacyShieldViewProps> = ({
  lang,
  state,
  onUpdateSettings,
  onToggleApp,
  onToggleWebsite,
  onAddApp,
  onAddWebsite,
  onRemoveCustomItem,
  onToggleWindowRule,
  onAddWindowRule,
  onDeleteWindowRule,
}) => {
  const [subTab, setSubTab] = useState<SubTab>('apps');
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [search, setSearch] = useState('');
  const [busyKey, setBusyKey] = useState<string | null>(null);

  // Compact inline "add custom item" form state
  const [showAddForm, setShowAddForm] = useState(false);
  const [newName, setNewName] = useState('');
  const [newSecondary, setNewSecondary] = useState('');

  const captureMode =
    state.settings.capture_mode === 'only_included'
      ? 'only_included'
      : 'all_except_excluded';
  const isExceptionsMode = captureMode === 'all_except_excluded';

  const includedAppsCount = useMemo(
    () => state.apps.filter((a) => a.included).length,
    [state.apps],
  );
  const excludedAppsCount = useMemo(
    () => state.apps.filter((a) => !a.included).length,
    [state.apps],
  );
  const includedSitesCount = useMemo(
    () => state.websites.filter((w) => w.included).length,
    [state.websites],
  );
  const excludedSitesCount = useMemo(
    () => state.websites.filter((w) => !w.included).length,
    [state.websites],
  );
  const activeWindowRulesCount = useMemo(
    () => state.window_rules.filter((r) => r.is_enabled).length,
    [state.window_rules],
  );

  const filteredApps = useMemo(() => {
    const q = search.trim().toLowerCase();
    return state.apps.filter((app) => {
      if (isExceptionsMode) {
        if (app.included) return false;
      } else {
        if (statusFilter === 'included' && !app.included) return false;
        if (statusFilter === 'excluded' && app.included) return false;
      }
      if (!q) return true;
      return (
        app.name.toLowerCase().includes(q) ||
        app.bundle_id.toLowerCase().includes(q)
      );
    });
  }, [state.apps, search, statusFilter, isExceptionsMode]);

  const matchingIncludedApps = useMemo(() => {
    if (!isExceptionsMode) return [];
    const q = search.trim().toLowerCase();
    if (!q) return [];
    return state.apps
      .filter(
        (app) =>
          app.included &&
          (app.name.toLowerCase().includes(q) || app.bundle_id.toLowerCase().includes(q)),
      )
      .slice(0, 12);
  }, [state.apps, search, isExceptionsMode]);

  const quickPickApps = useMemo(() => {
    if (!isExceptionsMode) return [];
    const q = newName.trim().toLowerCase();
    return state.apps
      .filter(
        (app) =>
          app.included &&
          (!q ||
            app.name.toLowerCase().includes(q) ||
            app.bundle_id.toLowerCase().includes(q)),
      )
      .slice(0, 10);
  }, [state.apps, newName, isExceptionsMode]);

  const filteredWebsites = useMemo(() => {
    const q = search.trim().toLowerCase();
    return state.websites.filter((site) => {
      if (isExceptionsMode) {
        if (site.included) return false;
      } else {
        if (statusFilter === 'included' && !site.included) return false;
        if (statusFilter === 'excluded' && site.included) return false;
      }
      if (!q) return true;
      return (
        site.domain.toLowerCase().includes(q) ||
        site.description.toLowerCase().includes(q)
      );
    });
  }, [state.websites, search, statusFilter, isExceptionsMode]);

  const matchingIncludedWebsites = useMemo(() => {
    if (!isExceptionsMode) return [];
    const q = search.trim().toLowerCase();
    if (!q) return [];
    return state.websites
      .filter(
        (site) =>
          site.included &&
          (site.domain.toLowerCase().includes(q) ||
            site.description.toLowerCase().includes(q)),
      )
      .slice(0, 12);
  }, [state.websites, search, isExceptionsMode]);

  const quickPickWebsites = useMemo(() => {
    if (!isExceptionsMode) return [];
    const q = newName.trim().toLowerCase();
    return state.websites
      .filter(
        (site) =>
          site.included &&
          (!q ||
            site.domain.toLowerCase().includes(q) ||
            site.description.toLowerCase().includes(q)),
      )
      .slice(0, 10);
  }, [state.websites, newName, isExceptionsMode]);

  const filteredWindowRules = useMemo(() => {
    const q = search.trim().toLowerCase();
    return state.window_rules.filter((r) => {
      if (statusFilter === 'included' && r.is_enabled) return false;
      if (statusFilter === 'excluded' && !r.is_enabled) return false;
      if (!q) return true;
      return (
        r.pattern.toLowerCase().includes(q) ||
        r.description.toLowerCase().includes(q)
      );
    });
  }, [state.window_rules, search, statusFilter]);

  const runBusy = async (key: string, fn: () => Promise<void>) => {
    setBusyKey(key);
    try {
      await fn();
    } finally {
      setBusyKey(null);
    }
  };

  const handleAddSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const val = newName.trim();
    if (!val) return;
    if (subTab === 'apps') {
      const defaultIncluded = captureMode === 'only_included';
      await runBusy('add_app', () =>
        onAddApp(val, newSecondary.trim(), defaultIncluded),
      );
    } else if (subTab === 'websites') {
      const defaultIncluded = captureMode === 'only_included';
      await runBusy('add_site', () => onAddWebsite(val, defaultIncluded));
    } else {
      await runBusy('add_win', () =>
        onAddWindowRule(
          val,
          newSecondary.trim() ||
            (lang === 'de' ? 'Benutzerdefinierte Fensterregel' : 'Custom window rule'),
        ),
      );
    }
    setNewName('');
    setNewSecondary('');
    setShowAddForm(false);
  };

  const renderAppRow = (app: PrivacyAppEntry) => (
    <div
      key={app.id}
      className="privacy-list-row"
      data-privacy-app={app.name}
      title={app.bundle_id}
    >
      <div className="privacy-row-left">
        <AppTileIcon app={app} />
        <div className="privacy-row-text">
          <span className="privacy-row-title">
            {app.name}
            {app.seen_in_context && app.included && (
              <span className="privacy-seen-pill">
                {lang === 'de' ? 'Erfasst' : 'Seen'}
              </span>
            )}
          </span>
        </div>
      </div>
      <div className="privacy-row-right">
        {app.is_custom && (
          <button
            type="button"
            className="privacy-row-remove"
            title={lang === 'de' ? 'Entfernen' : 'Remove'}
            onClick={() =>
              void runBusy(app.id, () =>
                onRemoveCustomItem('app', app.rule_id, app.bundle_id || app.name),
              )
            }
          >
            <Trash2 size={13} />
          </button>
        )}
        <span
          className={`privacy-status-text ${app.included ? 'is-included' : 'is-excluded'}`}
        >
          {app.included
            ? lang === 'de'
              ? 'Eingeschlossen'
              : 'Included'
            : lang === 'de'
              ? 'Ausgeschlossen'
              : 'Excluded'}
        </span>
        <PillSwitch
          id={`privacy-app-switch-${app.id}`}
          checked={app.included}
          disabled={busyKey === app.id}
          label={`${app.name}: ${app.included ? 'Eingeschlossen' : 'Ausgeschlossen'}`}
          onChange={(next) =>
            void runBusy(app.id, () =>
              onToggleApp(app.name, app.bundle_id, next),
            )
          }
        />
      </div>
    </div>
  );

  const renderWebsiteRow = (site: PrivacyShieldState['websites'][number]) => (
    <div
      key={site.id}
      className="privacy-list-row"
      data-privacy-site={site.domain}
    >
      <div className="privacy-row-left">
        <span
          className="privacy-app-icon"
          style={{
            background: site.included
              ? 'linear-gradient(135deg, #0284c7, #2563eb)'
              : 'linear-gradient(135deg, #52525b, #3f3f46)',
          }}
          aria-hidden="true"
        >
          <Globe size={14} />
        </span>
        <div className="privacy-row-text">
          <span className="privacy-row-title">
            {site.domain}
            {site.seen_in_context && site.included && (
              <span className="privacy-seen-pill">
                {lang === 'de' ? 'Besucht' : 'Visited'}
              </span>
            )}
          </span>
          {site.description && (
            <span className="privacy-row-sub">{site.description}</span>
          )}
        </div>
      </div>
      <div className="privacy-row-right">
        {site.is_custom && (
          <button
            type="button"
            className="privacy-row-remove"
            title={lang === 'de' ? 'Entfernen' : 'Remove'}
            onClick={() =>
              void runBusy(site.id, () =>
                onRemoveCustomItem('website', site.rule_id, site.domain),
              )
            }
          >
            <Trash2 size={13} />
          </button>
        )}
        <span
          className={`privacy-status-text ${site.included ? 'is-included' : 'is-excluded'}`}
        >
          {site.included
            ? lang === 'de'
              ? 'Eingeschlossen'
              : 'Included'
            : lang === 'de'
              ? 'Ausgeschlossen'
              : 'Excluded'}
        </span>
        <PillSwitch
          id={`privacy-site-switch-${site.id}`}
          checked={site.included}
          disabled={busyKey === site.id}
          label={`${site.domain}: ${site.included ? 'Eingeschlossen' : 'Ausgeschlossen'}`}
          onChange={(next) =>
            void runBusy(site.id, () => onToggleWebsite(site.domain, next))
          }
        />
      </div>
    </div>
  );

  const renderWindowRow = (rule: PrivacyRule) => {
    // Window rules block matching windows when `is_enabled` is true.
    const isProtected = rule.is_enabled;
    return (
      <div key={rule.id} className="privacy-list-row" data-rule-id={rule.id}>
        <div className="privacy-row-left">
          <span
            className="privacy-app-icon"
            style={{ background: 'linear-gradient(135deg, #475569, #334155)' }}
            aria-hidden="true"
          >
            <Shield size={14} />
          </span>
          <div className="privacy-row-text">
            <span className="privacy-row-title">{rule.description}</span>
            <code className="privacy-row-sub">{rule.pattern}</code>
          </div>
        </div>
        <div className="privacy-row-right">
          {!rule.is_builtin && (
            <button
              type="button"
              className="privacy-row-remove"
              title={lang === 'de' ? 'Entfernen' : 'Remove'}
              onClick={() => runBusy(rule.id, () => onDeleteWindowRule(rule.id))}
            >
              <Trash2 size={13} />
            </button>
          )}
          <span className={`privacy-status-text ${isProtected ? 'is-excluded' : 'is-included'}`}>
            {isProtected
              ? lang === 'de'
                ? 'Blockiert'
                : 'Blocked'
              : lang === 'de'
                ? 'Inaktiv'
                : 'Off'}
          </span>
          <PillSwitch
            checked={isProtected}
            disabled={busyKey === rule.id}
            label={rule.description}
            onChange={(next) => runBusy(rule.id, () => onToggleWindowRule(rule.id, next))}
          />
        </div>
      </div>
    );
  };

  return (
    <div className="privacy-shield-shell" id="privacy-shield-page">
      <p className="privacy-shield-intro">
        {lang === 'de'
          ? 'Steuere, was backtext sehen darf. Ausgeschlossene Inhalte erscheinen nicht in deinem lokalen Kontext.'
          : "Control what backtext can see. Excluded content won't appear in your local context."}
      </p>

      {/* Card 1: Which apps backtext sees */}
      <section className="privacy-setting-card">
        <div className="privacy-setting-copy">
          <h2 className="privacy-setting-title">
            {lang === 'de' ? 'Welche Apps backtext sieht' : 'Which apps backtext sees'}
          </h2>
          <p className="privacy-setting-desc">
            {isExceptionsMode
              ? lang === 'de'
                ? 'Alle Apps & Websites werden automatisch erfasst — unten erscheinen nur deine Ausnahmen.'
                : 'All apps & websites are captured automatically — only your exceptions are listed below.'
              : lang === 'de'
                ? 'Nur explizit eingeschaltete Apps werden gelesen. Alle anderen bleiben vollständig unsichtbar.'
                : 'Only explicitly turned-on apps are captured. Everything else stays invisible.'}
          </p>
        </div>
        <select
          id="privacy-capture-mode-select"
          className="select-field privacy-mode-select"
          value={captureMode}
          disabled={busyKey === 'capture_mode'}
          onChange={(e) => {
            const nextMode =
              e.target.value === 'only_included' ? 'only_included' : 'all_except_excluded';
            void runBusy('capture_mode', () =>
              onUpdateSettings({ captureMode: nextMode }),
            );
          }}
        >
          <option value="all_except_excluded">
            {lang === 'de' ? 'Alle Apps, mit Ausnahmen' : 'All apps, with exceptions'}
          </option>
          <option value="only_included">
            {lang === 'de' ? 'Nur ausgewählte Apps' : 'Only selected apps'}
          </option>
        </select>
      </section>

      {/* Card 2: Hide passwords and card numbers */}
      <section className="privacy-setting-card">
        <div className="privacy-setting-copy">
          <h2 className="privacy-setting-title">
            {lang === 'de'
              ? 'Passwörter & Kartendaten verbergen'
              : 'Hide passwords and card numbers'}
          </h2>
          <p className="privacy-setting-desc">
            {lang === 'de'
              ? 'Ersetzt erkannte Passwörter, API-Keys, Einmalcodes, Kreditkarten- und Kontonummern vor dem lokalen Speichern durch Platzhalter.'
              : 'Replaces recognized passwords, keys, one-time codes, card numbers and bank numbers with a placeholder before local storage.'}
          </p>
        </div>
        <PillSwitch
          id="privacy-scrub-secrets-toggle"
          checked={state.settings.scrub_secrets_enabled}
          disabled={busyKey === 'scrub_secrets'}
          label={
            lang === 'de'
              ? 'Passwörter und Kartendaten verbergen'
              : 'Hide passwords and card numbers'
          }
          onChange={(next) =>
            void runBusy('scrub_secrets', () =>
              onUpdateSettings({ scrubSecretsEnabled: next }),
            )
          }
        />
      </section>

      {/* Segmented Sub-Tabs: Apps | Websites | Fensterregeln */}
      <div className="privacy-subtab-bar">
        <div className="privacy-segmented">
          <button
            type="button"
            id="privacy-subtab-apps"
            className={`privacy-seg-btn ${subTab === 'apps' ? 'active' : ''}`}
            onClick={() => {
              setSubTab('apps');
              setShowAddForm(false);
            }}
          >
            {isExceptionsMode ? `Apps (${excludedAppsCount})` : `Apps (${includedAppsCount})`}
          </button>
          <button
            type="button"
            id="privacy-subtab-websites"
            className={`privacy-seg-btn ${subTab === 'websites' ? 'active' : ''}`}
            onClick={() => {
              setSubTab('websites');
              setShowAddForm(false);
            }}
          >
            {isExceptionsMode
              ? `Websites (${excludedSitesCount})`
              : `Websites (${includedSitesCount})`}
          </button>
          <button
            type="button"
            id="privacy-subtab-windows"
            className={`privacy-seg-btn ${subTab === 'windows' ? 'active' : ''}`}
            onClick={() => {
              setSubTab('windows');
              setShowAddForm(false);
            }}
          >
            {lang === 'de'
              ? `Fenstertitel (${state.window_rules.length})`
              : `Windows (${state.window_rules.length})`}
          </button>
        </div>

        <button
          type="button"
          id="privacy-add-toggle-btn"
          className="mini-btn"
          onClick={() => setShowAddForm((v) => !v)}
        >
          {showAddForm ? <X size={12} /> : <Plus size={12} />}
          {subTab === 'apps'
            ? isExceptionsMode
              ? lang === 'de'
                ? 'Ausnahme hinzufügen'
                : 'Add exception'
              : lang === 'de'
                ? 'App hinzufügen'
                : 'Add app'
            : subTab === 'websites'
              ? isExceptionsMode
                ? lang === 'de'
                  ? 'Ausnahme hinzufügen'
                  : 'Add exception'
                : lang === 'de'
                  ? 'Website hinzufügen'
                  : 'Add website'
              : lang === 'de'
                ? 'Regel hinzufügen'
                : 'Add rule'}
        </button>
      </div>

      {/* Inline Custom Add Bar (+ quick-pick suggestions in Exceptions mode) */}
      {showAddForm && (
        <div className="privacy-inline-add-panel">
          <form onSubmit={handleAddSubmit} className="privacy-inline-add-form">
            <input
              id="privacy-add-primary-input"
              className="input-field"
              style={{ flex: 1, minWidth: 180 }}
              value={newName}
              onChange={(e) => setNewName(e.target.value)}
              placeholder={
                subTab === 'apps'
                  ? lang === 'de'
                    ? 'App-Name (z. B. Signal, Banking4)'
                    : 'App name (e.g. Signal)'
                  : subTab === 'websites'
                    ? lang === 'de'
                      ? 'Domain (z. B. bank.example.de)'
                      : 'Domain (e.g. bank.example.com)'
                    : lang === 'de'
                      ? 'Fenstertitel-Muster (z. B. Gehaltsabrechnung|Vertraulich)'
                      : 'Window title pattern (e.g. Payroll|Confidential)'
              }
              autoFocus
            />
            {subTab !== 'websites' && (
              <input
                id="privacy-add-secondary-input"
                className="input-field"
                style={{ flex: 1, minWidth: 170 }}
                value={newSecondary}
                onChange={(e) => setNewSecondary(e.target.value)}
                placeholder={
                  subTab === 'apps'
                    ? lang === 'de'
                      ? 'Bundle-ID (optional, z. B. org.whispersystems.signal-desktop)'
                      : 'Bundle ID (optional)'
                    : lang === 'de'
                      ? 'Beschreibung (optional)'
                      : 'Description (optional)'
                }
              />
            )}
            <button type="submit" id="privacy-add-submit-btn" className="btn btn-primary">
              <Plus size={13} />
              {isExceptionsMode && subTab !== 'windows'
                ? lang === 'de'
                  ? 'Ausschließen'
                  : 'Exclude'
                : lang === 'de'
                  ? 'Hinzufügen'
                  : 'Add'}
            </button>
          </form>

          {isExceptionsMode && subTab === 'apps' && quickPickApps.length > 0 && (
            <div className="privacy-quickpick-wrap">
              <span className="privacy-quickpick-label">
                {lang === 'de'
                  ? 'Erkannte Apps direkt ausschließen:'
                  : 'Exclude a known app:'}
              </span>
              <div className="privacy-quickpick-chips">
                {quickPickApps.map((app) => (
                  <button
                    key={app.id}
                    type="button"
                    className="mini-btn"
                    disabled={busyKey === app.id}
                    onClick={() =>
                      void runBusy(app.id, () =>
                        onToggleApp(app.name, app.bundle_id, false),
                      )
                    }
                  >
                    <Plus size={11} />
                    {app.name}
                  </button>
                ))}
              </div>
            </div>
          )}

          {isExceptionsMode && subTab === 'websites' && quickPickWebsites.length > 0 && (
            <div className="privacy-quickpick-wrap">
              <span className="privacy-quickpick-label">
                {lang === 'de'
                  ? 'Bekannte Websites direkt ausschließen:'
                  : 'Exclude a known website:'}
              </span>
              <div className="privacy-quickpick-chips">
                {quickPickWebsites.map((site) => (
                  <button
                    key={site.id}
                    type="button"
                    className="mini-btn"
                    disabled={busyKey === site.id}
                    onClick={() =>
                      void runBusy(site.id, () => onToggleWebsite(site.domain, false))
                    }
                  >
                    <Plus size={11} />
                    {site.domain}
                  </button>
                ))}
              </div>
            </div>
          )}
        </div>
      )}

      {/* Prompt & Counter Line */}
      <div className="privacy-meta-row">
        <span>
          {subTab === 'apps'
            ? isExceptionsMode
              ? lang === 'de'
                ? 'Ausgeschlossene Apps — alle anderen Apps werden automatisch erfasst.'
                : 'Excluded apps — all other apps are captured automatically.'
              : lang === 'de'
                ? 'Schalte Apps ein, die backtext lesen darf.'
                : 'Turn on apps backtext can read.'
            : subTab === 'websites'
              ? isExceptionsMode
                ? lang === 'de'
                  ? 'Ausgeschlossene Websites — alle anderen Websites werden automatisch erfasst.'
                  : 'Excluded websites — all other websites are captured automatically.'
                : lang === 'de'
                  ? 'Schalte Websites ein, die backtext im Browser erfassen darf.'
                  : 'Turn on websites backtext can read in your browser.'
              : lang === 'de'
                ? 'Fenstertitel-Muster gelten in jedem Modus als harter Schutz.'
                : 'Window title rules always block matching windows in every mode.'}
        </span>
        <span className="privacy-included-count" id="privacy-included-counter">
          {subTab === 'apps'
            ? isExceptionsMode
              ? lang === 'de'
                ? `${excludedAppsCount} ${excludedAppsCount === 1 ? 'Ausnahme' : 'Ausnahmen'}`
                : `${excludedAppsCount} ${excludedAppsCount === 1 ? 'exception' : 'exceptions'}`
              : lang === 'de'
                ? `${includedAppsCount} Apps eingeschlossen`
                : `${includedAppsCount} apps included`
            : subTab === 'websites'
              ? isExceptionsMode
                ? lang === 'de'
                  ? `${excludedSitesCount} ${excludedSitesCount === 1 ? 'Ausnahme' : 'Ausnahmen'}`
                  : `${excludedSitesCount} ${excludedSitesCount === 1 ? 'exception' : 'exceptions'}`
                : lang === 'de'
                  ? `${includedSitesCount} Websites eingeschlossen`
                  : `${includedSitesCount} websites included`
              : lang === 'de'
                ? `${activeWindowRulesCount} Regeln aktiv`
                : `${activeWindowRulesCount} rules active`}
        </span>
      </div>

      {/* Search Bar (+ All / Included / Excluded Filter Pills in only_included / windows mode) */}
      <div className="privacy-toolbar-row">
        <div className="privacy-search-wrap">
          <Search size={14} className="privacy-search-icon" />
          <input
            id="privacy-search-input"
            className="privacy-search-input"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            placeholder={
              subTab === 'apps'
                ? isExceptionsMode
                  ? lang === 'de'
                    ? 'Ausnahmen durchsuchen oder App zum Ausschließen finden…'
                    : 'Search exceptions or find an app to exclude…'
                  : lang === 'de'
                    ? 'Apps durchsuchen…'
                    : 'Search applications…'
                : subTab === 'websites'
                  ? isExceptionsMode
                    ? lang === 'de'
                      ? 'Ausnahmen durchsuchen oder Website zum Ausschließen finden…'
                      : 'Search exceptions or find a website to exclude…'
                    : lang === 'de'
                      ? 'Websites durchsuchen…'
                      : 'Search websites…'
                  : lang === 'de'
                    ? 'Fensterregeln durchsuchen…'
                    : 'Search window rules…'
            }
          />
          {search && (
            <button
              type="button"
              className="privacy-search-clear"
              onClick={() => setSearch('')}
              aria-label="Suche leeren"
            >
              <X size={12} />
            </button>
          )}
        </div>

        {(!isExceptionsMode || subTab === 'windows') && (
          <div className="privacy-segmented">
            {(
              [
                ['all', lang === 'de' ? 'Alle' : 'All'],
                ['included', lang === 'de' ? 'Eingeschlossen' : 'Included'],
                ['excluded', lang === 'de' ? 'Ausgeschlossen' : 'Excluded'],
              ] as const
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                id={`privacy-filter-${key}`}
                className={`privacy-seg-btn ${statusFilter === key ? 'active' : ''}`}
                onClick={() => setStatusFilter(key)}
              >
                {label}
              </button>
            ))}
          </div>
        )}
      </div>

      {/* List Container */}
      <section className="privacy-list-card" id="privacy-items-list">
        {subTab === 'apps' &&
          (filteredApps.length === 0 && matchingIncludedApps.length === 0 ? (
            <div className="privacy-empty-state">
              <div>
                {isExceptionsMode && !search.trim()
                  ? lang === 'de'
                    ? 'Keine App-Ausnahmen festgelegt — backtext erfasst aktuell alle Apps.'
                    : 'No app exceptions configured — backtext currently captures all apps.'
                  : lang === 'de'
                    ? 'Keine passenden Apps gefunden.'
                    : 'No matching applications found.'}
              </div>
              {isExceptionsMode && !search.trim() && (
                <button
                  type="button"
                  className="mini-btn"
                  style={{ marginTop: 10 }}
                  onClick={() => setShowAddForm(true)}
                >
                  <Plus size={12} />
                  {lang === 'de' ? 'Erste Ausnahme hinzufügen' : 'Add first exception'}
                </button>
              )}
            </div>
          ) : (
            <>
              {filteredApps.map(renderAppRow)}
              {matchingIncludedApps.length > 0 && (
                <>
                  <div className="privacy-list-divider">
                    {lang === 'de'
                      ? 'Weitere Apps — ausschalten zum Ausschließen'
                      : 'Other apps — turn off to exclude'}
                  </div>
                  {matchingIncludedApps.map(renderAppRow)}
                </>
              )}
            </>
          ))}

        {subTab === 'websites' &&
          (filteredWebsites.length === 0 && matchingIncludedWebsites.length === 0 ? (
            <div className="privacy-empty-state">
              <div>
                {isExceptionsMode && !search.trim()
                  ? lang === 'de'
                    ? 'Keine Website-Ausnahmen festgelegt — backtext erfasst aktuell alle Websites.'
                    : 'No website exceptions configured — backtext currently captures all websites.'
                  : lang === 'de'
                    ? 'Keine passenden Websites gefunden.'
                    : 'No matching websites found.'}
              </div>
              {isExceptionsMode && !search.trim() && (
                <button
                  type="button"
                  className="mini-btn"
                  style={{ marginTop: 10 }}
                  onClick={() => setShowAddForm(true)}
                >
                  <Plus size={12} />
                  {lang === 'de' ? 'Erste Ausnahme hinzufügen' : 'Add first exception'}
                </button>
              )}
            </div>
          ) : (
            <>
              {filteredWebsites.map(renderWebsiteRow)}
              {matchingIncludedWebsites.length > 0 && (
                <>
                  <div className="privacy-list-divider">
                    {lang === 'de'
                      ? 'Weitere Websites — ausschalten zum Ausschließen'
                      : 'Other websites — turn off to exclude'}
                  </div>
                  {matchingIncludedWebsites.map(renderWebsiteRow)}
                </>
              )}
            </>
          ))}

        {subTab === 'windows' &&
          (filteredWindowRules.length === 0 ? (
            <div className="privacy-empty-state">
              {lang === 'de'
                ? 'Keine Fensterregeln für diesen Filter gefunden.'
                : 'No window rules match this filter.'}
            </div>
          ) : (
            filteredWindowRules.map(renderWindowRow)
          ))}
      </section>
    </div>
  );
};
