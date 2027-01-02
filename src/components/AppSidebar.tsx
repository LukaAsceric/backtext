import React from 'react';
import {
  Calendar,
  CheckSquare,
  FileText,
  Layers,
  Moon,
  PanelLeftClose,
  PanelLeftOpen,
  Search,
  Settings,
  Sliders,
  Sparkles,
  Sun,
  Users,
} from 'lucide-react';
import type { CaptureStatus, Language } from '../types';
import type { GuideNavKey } from './SetupGuide';
import { t } from '../lib/i18n';
import { navShortcutLabel } from '../lib/appShortcuts';

interface AppSidebarProps {
  lang: Language;
  navCollapsed: boolean;
  activeNav: GuideNavKey;
  theme: 'light' | 'dark';
  status: CaptureStatus;
  mcpPort: number;
  counts: {
    meetings: number;
    episodes: number;
    persons: number;
    recipesAndTemplates: number;
    contextTaskSuggestions?: number;
  };
  updateVersion: string | null;
  onTitlebarMouseDown: (e: React.MouseEvent<HTMLElement>) => void;
  onToggleNavCollapsed: () => void;
  onExpandSidebar: () => void;
  onToggleTheme: () => void;
  onPause: (minutes: number | null) => void;
  onSelectNav: (nav: GuideNavKey) => void;
  onOpenRecipes: () => void;
  onOpenSearch: () => void;
}

export const AppSidebar: React.FC<AppSidebarProps> = ({
  lang,
  navCollapsed,
  activeNav,
  theme,
  status,
  mcpPort,
  counts,
  updateVersion,
  onTitlebarMouseDown,
  onToggleNavCollapsed,
  onExpandSidebar,
  onToggleTheme,
  onPause,
  onSelectNav,
  onOpenRecipes,
  onOpenSearch,
}) => (
  <aside className={`sidebar ${navCollapsed ? 'collapsed' : ''}`}>
    {/* Integrated macOS Overlay Titlebar Drag Strip */}
    <div
      className="sidebar-titlebar-drag"
      data-tauri-drag-region
      onMouseDown={onTitlebarMouseDown}
    />

    <div
      className="brand-row"
      data-tauri-drag-region
      onMouseDown={onTitlebarMouseDown}
    >
      <div className="brand-mark" title="backtext">
        <span className="brand-glyph">bt</span>
        <span className="brand-text">backtext</span>
      </div>
      <div className="brand-actions">
        <button
          type="button"
          id="toggle-main-sidebar-btn"
          className="mini-btn"
          onClick={onToggleNavCollapsed}
          title={
            navCollapsed
              ? lang === 'de'
                ? 'Hauptmenü ausklappen'
                : 'Expand sidebar'
              : lang === 'de'
                ? 'Hauptmenü einklappen'
                : 'Collapse sidebar'
          }
        >
          {navCollapsed ? <PanelLeftOpen size={12} /> : <PanelLeftClose size={12} />}
        </button>
        <button
          type="button"
          id="theme-toggle-btn"
          className="mini-btn brand-theme-btn"
          onClick={onToggleTheme}
          title="Theme wechseln"
        >
          {theme === 'light' ? <Moon size={12} /> : <Sun size={12} />}
        </button>
      </div>
    </div>

    {/* Compact Status Dot when Sidebar is Collapsed to Icon-Rail */}
    <button
      type="button"
      className="sidebar-collapsed-status"
      onClick={onExpandSidebar}
      title={
        status.mode === 'recording_meeting'
          ? `${t(lang, 'statusRecording')} — Klicken zum Aufklappen`
          : status.mode === 'paused'
            ? `${t(lang, 'statusPaused')} — Klicken zum Aufklappen`
            : `${t(lang, 'statusActive')} (MCP :${mcpPort})`
      }
    >
      <span
        className={`status-dot ${
          status.mode === 'recording_meeting'
            ? 'recording'
            : status.mode === 'paused'
              ? 'paused'
              : 'active'
        }`}
      />
    </button>

    {/* Littlebird-inspired Live Context & Pause Control Pill (Fixed-width clipper prevents button squish during expand!) */}
    <div className="status-box-clip">
      <div className="status-box">
        <div className="status-indicator-row">
          <div className="status-dot-label">
            <span
              className={`status-dot ${
                status.mode === 'recording_meeting'
                  ? 'recording'
                  : status.mode === 'paused'
                    ? 'paused'
                    : 'active'
              }`}
            />
            <span>
              {status.mode === 'recording_meeting'
                ? t(lang, 'statusRecording')
                : status.mode === 'paused'
                  ? t(lang, 'statusPaused')
                  : t(lang, 'statusActive')}
            </span>
          </div>

          {status.mode === 'paused' ? (
            <button
              type="button"
              id="toggle-capture-pause-btn"
              className="mini-btn active-choice"
              onClick={() => onPause(null)}
            >
              {t(lang, 'resume')}
            </button>
          ) : (
            <button
              type="button"
              id="toggle-capture-pause-btn"
              className="mini-btn"
              onClick={() => onPause(0)}
            >
              Pause
            </button>
          )}
        </div>
      </div>
    </div>

    <div className="nav-section-label">{t(lang, 'navWorkspace')}</div>
    <nav className="nav-list">
      <button
        type="button"
        id="open-search-btn"
        title={`${lang === 'de' ? 'Alles durchsuchen' : 'Search everything'} (⇧⌘F)`}
        className="nav-item"
        onClick={onOpenSearch}
      >
        <span className="nav-item-left">
          <Search size={15} />
          <span className="nav-label-text">{lang === 'de' ? 'Suchen' : 'Search'}</span>
        </span>
      </button>

      <button
        type="button"
        id="nav-today"
        title={`${t(lang, 'today')} (${navShortcutLabel('today')})`}
        className={`nav-item ${activeNav === 'today' ? 'selected' : ''}`}
        onClick={() => onSelectNav('today')}
      >
        <span className="nav-item-left">
          <Calendar size={15} />
          <span className="nav-label-text">{t(lang, 'today')}</span>
        </span>
      </button>

      <button
        type="button"
        id="nav-tasks"
        title={`${t(lang, 'tasks')} (${navShortcutLabel('tasks')})`}
        className={`nav-item ${activeNav === 'tasks' ? 'selected' : ''}`}
        onClick={() => onSelectNav('tasks')}
      >
        <span className="nav-item-left">
          <CheckSquare size={15} />
          <span className="nav-label-text">{t(lang, 'tasks')}</span>
        </span>
        {(counts.contextTaskSuggestions ?? 0) > 0 && (
          <span className="nav-badge nav-badge-accent">{counts.contextTaskSuggestions}</span>
        )}
      </button>

      <button
        type="button"
        id="nav-meetings"
        title={`${t(lang, 'meetings')} (${navShortcutLabel('meetings')})`}
        className={`nav-item ${activeNav === 'meetings' ? 'selected' : ''}`}
        onClick={() => onSelectNav('meetings')}
      >
        <span className="nav-item-left">
          <FileText size={15} />
          <span className="nav-label-text">{t(lang, 'meetings')}</span>
        </span>
        <span className="nav-badge">{counts.meetings}</span>
      </button>

      <button
        type="button"
        id="nav-context"
        title={`${t(lang, 'context')} (${navShortcutLabel('context')})`}
        className={`nav-item ${activeNav === 'context' ? 'selected' : ''}`}
        onClick={() => onSelectNav('context')}
      >
        <span className="nav-item-left">
          <Layers size={15} />
          <span className="nav-label-text">{t(lang, 'context')}</span>
        </span>
        <span className="nav-badge">{counts.episodes}</span>
      </button>

      <button
        type="button"
        id="nav-people"
        title={`${t(lang, 'people')} (${navShortcutLabel('people')})`}
        className={`nav-item ${activeNav === 'people' ? 'selected' : ''}`}
        onClick={() => onSelectNav('people')}
      >
        <span className="nav-item-left">
          <Users size={15} />
          <span className="nav-label-text">{t(lang, 'people')}</span>
        </span>
        <span className="nav-badge">{counts.persons}</span>
      </button>
    </nav>

    <div className="nav-section-label">{t(lang, 'navSystem')}</div>
    <nav className="nav-list">
      <button
        type="button"
        id="nav-recipes"
        title={`${t(lang, 'recipes')} (${navShortcutLabel('recipes')})`}
        className={`nav-item ${activeNav === 'recipes' ? 'selected' : ''}`}
        onClick={onOpenRecipes}
      >
        <span className="nav-item-left">
          <Sparkles size={15} />
          <span className="nav-label-text">{t(lang, 'recipes')}</span>
        </span>
        <span className="nav-badge">{counts.recipesAndTemplates}</span>
      </button>

      <button
        type="button"
        id="nav-personalization"
        title={`${t(lang, 'personalization')} (${navShortcutLabel('personalization')})`}
        className={`nav-item ${activeNav === 'personalization' ? 'selected' : ''}`}
        onClick={() => onSelectNav('personalization')}
      >
        <span className="nav-item-left">
          <Sliders size={15} />
          <span className="nav-label-text">{t(lang, 'personalization')}</span>
        </span>
        <span className="nav-badge">{lang.toUpperCase()}</span>
      </button>
    </nav>

    <div className="sidebar-footer">
      <button
        type="button"
        id="nav-settings"
        title={
          updateVersion
            ? `${t(lang, 'settings')} · Update v${updateVersion} verfügbar`
            : `${t(lang, 'settings')} (${navShortcutLabel('settings')})`
        }
        className={`nav-item sidebar-settings-btn ${activeNav === 'settings' ? 'selected' : ''}`}
        onClick={() => onSelectNav('settings')}
      >
        <span className="nav-item-left">
          <Settings size={15} />
          <span className="nav-label-text">{t(lang, 'settings')}</span>
        </span>
        {updateVersion && (
          <span className="nav-badge" style={{ background: 'var(--accent-sage)', color: '#fff' }}>
            v{updateVersion}
          </span>
        )}
      </button>
    </div>
  </aside>
);
